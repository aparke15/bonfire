use crate::{
    config::Environment,
    resolve::{SteamIdToken, parse_steam_id64},
};
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::ErrorKind,
};

#[derive(Debug, Clone)]
pub struct SteamInstall {
    /// Discovered Steam roots (each containing `steamapps/libraryfolders.vdf`).
    pub roots: Vec<Utf8PathBuf>,
    pub libraries: Vec<Utf8PathBuf>,
    /// The apps [`discover`] was asked for that are installed, by app ID.
    pub apps: HashMap<u32, SteamApp>,
}

/// Locally cached Steam library hero art for one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroArt {
    /// Full-resolution hero image (custom grid art or `library_hero.jpg`).
    pub hero: Utf8PathBuf,
    /// Optional small pre-blurred placeholder (`library_hero_blur.jpg`,
    /// 192×62) sitting next to `library_hero.jpg`.
    pub blur: Option<Utf8PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SteamApp {
    pub appid: u32,
    pub name: String,
    pub steamapps_dir: Utf8PathBuf,
    pub install_dir: Utf8PathBuf,
}

/// Finds Steam libraries from `roots` (the Steam root override if one is
/// set, otherwise [`Environment::steam_roots`]), and where the apps in
/// `appids` are installed in them. Roots without a `libraryfolders.vdf` are
/// skipped.
///
/// Only the manifests of `appids` are read; Steam names each one
/// `appmanifest_<appid>.acf`.
pub fn discover(roots: &[Utf8PathBuf], appids: &HashSet<u32>) -> anyhow::Result<SteamInstall> {
    let mut found_roots = vec![];
    let mut libraries = vec![];
    for root in roots {
        let libvdf = root.join("steamapps/libraryfolders.vdf");
        if !libvdf.exists() {
            continue;
        }

        found_roots.push(root.clone());
        libraries.push(root.join("steamapps"));

        let txt = fs::read_to_string(&libvdf)?;
        for path in parse_libraryfolders_paths(&txt) {
            let p = Utf8PathBuf::from(path).join("steamapps");
            if p.exists() {
                libraries.push(p);
            }
        }
    }

    libraries.sort();
    libraries.dedup();

    let mut apps = HashMap::new();

    for lib in &libraries {
        for &appid in appids {
            let txt = match fs::read_to_string(lib.join(format!("appmanifest_{appid}.acf"))) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                txt => txt?,
            };
            if parse_vdf_value(&txt, "appid") != Some(appid.to_string()) {
                continue;
            }

            let name = parse_vdf_value(&txt, "name").unwrap_or_default();
            let installdir = parse_vdf_value(&txt, "installdir").unwrap_or_default();

            apps.insert(
                appid,
                SteamApp {
                    appid,
                    name,
                    steamapps_dir: lib.clone(),
                    install_dir: lib.join("common").join(installdir),
                },
            );
        }
    }

    Ok(SteamInstall {
        roots: found_roots,
        libraries,
        apps,
    })
}

/// Finds locally cached Steam library hero art for `appid` across `roots`,
/// best first. Uses only files the player's own Steam client has already
/// cached on disk; never performs network access. The caller decodes them and
/// takes the first that is an image of the right shape.
///
/// Lookup order (matched by file name; only the subfolder in step 3 may be
/// hashed):
///
/// 1. Custom grid art:
///    `<steam_root>/userdata/<accountid>/config/grid/<appid>_hero.{png,jpg}`,
///    when `steam_id64` is provided (`accountid = steam_id64 − 76561197960265728`).
///    (Unverified against a real Steam install.)
/// 2. Flat library cache (most games):
///    `<steam_root>/appcache/librarycache/<appid>/library_hero.jpg`.
/// 3. Hashed-subfolder library cache (e.g. Elden Ring Nightreign, app 2622380):
///    `<steam_root>/appcache/librarycache/<appid>/*/library_hero.jpg`,
///    searching one level of subfolders only.
///
/// For steps 2 and 3, an adjacent `library_hero_blur.jpg` (192×62) is
/// returned alongside as a fast placeholder.
pub fn find_hero_art(roots: &[Utf8PathBuf], appid: u32, steam_id64: Option<&str>) -> Vec<HeroArt> {
    let mut found = Vec::new();
    if let Some(id) = steam_id64.and_then(|id| parse_steam_id64(id).ok()) {
        let account_dir = SteamIdToken::AccountId.format(id);
        for root in roots {
            let grid_dir = root.join("userdata").join(&account_dir).join("config/grid");
            for ext in ["png", "jpg"] {
                found.push(HeroArt {
                    hero: grid_dir.join(format!("{appid}_hero.{ext}")),
                    blur: None,
                });
            }
        }
    }

    let app_dirs = roots
        .iter()
        .map(|root| root.join(format!("appcache/librarycache/{appid}")))
        .collect::<Vec<_>>();
    found.extend(app_dirs.iter().map(|dir| library_hero_in_dir(dir)));
    for app_dir in &app_dirs {
        let Ok(entries) = app_dir.read_dir_utf8() else {
            continue;
        };
        let mut subdirs = entries
            .filter_map(Result::ok)
            .map(|entry| entry.into_path())
            .collect::<Vec<_>>();
        subdirs.sort();
        found.extend(subdirs.iter().map(|dir| library_hero_in_dir(dir)));
    }

    found.retain(|art| art.hero.is_file());
    found
}

fn library_hero_in_dir(dir: &Utf8Path) -> HeroArt {
    HeroArt {
        hero: dir.join("library_hero.jpg"),
        blur: Some(dir.join("library_hero_blur.jpg")).filter(|blur| blur.is_file()),
    }
}

/// Where Steam is usually installed on this host. Called once, while
/// [`Environment::from_process`] captures the host.
pub(crate) fn default_roots(env: &Environment) -> Vec<Utf8PathBuf> {
    let mut roots = platform_roots(env);
    roots.sort();
    roots.dedup();
    roots
}

#[cfg(target_os = "windows")]
fn platform_roots(env: &Environment) -> Vec<Utf8PathBuf> {
    let mut roots = windows_registry_steam_roots();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(root) = env.var(var) {
            roots.push(Utf8PathBuf::from(root).join("Steam"));
        }
    }
    roots
}

#[cfg(not(target_os = "windows"))]
fn platform_roots(env: &Environment) -> Vec<Utf8PathBuf> {
    let Some(home) = &env.home_dir else {
        return Vec::new();
    };
    [
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ]
    .into_iter()
    .map(|path| home.join(path))
    .collect()
}

#[cfg(target_os = "windows")]
fn windows_registry_steam_roots() -> Vec<Utf8PathBuf> {
    use winreg::{RegKey, enums::*};

    let mut roots = Vec::new();
    for (hive, subkey) in [
        (HKEY_CURRENT_USER, "Software\\Valve\\Steam"),
        (HKEY_LOCAL_MACHINE, "Software\\Valve\\Steam"),
        (HKEY_LOCAL_MACHINE, "Software\\WOW6432Node\\Valve\\Steam"),
    ] {
        let key = RegKey::predef(hive);
        let Ok(steam_key) = key.open_subkey(subkey) else {
            continue;
        };
        let Ok(path) = steam_key.get_value::<String, _>("InstallPath") else {
            continue;
        };
        roots.push(Utf8PathBuf::from(path));
    }

    roots
}

fn parse_libraryfolders_paths(txt: &str) -> Vec<String> {
    txt.lines()
        .filter_map(|line| parse_kv_line(line).filter(|(k, _)| k == "path"))
        .map(|(_, v)| v.replace('\\', "/"))
        .collect()
}

fn parse_vdf_value(txt: &str, key: &str) -> Option<String> {
    txt.lines()
        .filter_map(parse_kv_line)
        .find_map(|(k, v)| (k == key).then_some(v))
}

fn parse_kv_line(line: &str) -> Option<(String, String)> {
    let mut parts = line.split('"').filter(|s| !s.trim().is_empty());

    let key = parts.next()?.trim().to_string();
    let value = parts.next()?.trim().to_string();

    Some((key, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, app_manifest, temp_dir};

    #[test]
    fn discovers_apps_from_secondary_libraryfolders_path() {
        let root = fake_steam_root();
        let primary_steamapps = root.join("steamapps");
        let secondary_root = temp_dir();
        let secondary_steamapps = secondary_root.join("steamapps");

        fs::create_dir_all(&secondary_steamapps).unwrap();
        fs::write(
            primary_steamapps.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n  \"1\"\n  {{\n    \"path\" \"{}\"\n  }}\n}}\n",
                secondary_root.as_str().replace('/', "\\")
            ),
        )
        .unwrap();
        fs::write(
            secondary_steamapps.join("appmanifest_374320.acf"),
            app_manifest(374320, "DARK SOULS III"),
        )
        .unwrap();

        let install = discover(&[root.to_path_buf()], &HashSet::from([374320])).unwrap();
        let app = install.apps.get(&374320).unwrap();

        assert!(install.libraries.contains(&primary_steamapps));
        assert!(install.libraries.contains(&secondary_steamapps));
        assert_eq!(app.steamapps_dir, secondary_steamapps);
        assert_eq!(
            app.install_dir,
            secondary_steamapps.join("common/DARK SOULS III")
        );
    }

    #[test]
    fn reads_only_the_manifests_of_the_apps_asked_for() {
        let root = fake_steam_root();
        let steamapps = root.join("steamapps");
        fs::write(
            steamapps.join("appmanifest_374320.acf"),
            app_manifest(374320, "DARK SOULS III"),
        )
        .unwrap();
        fs::write(
            steamapps.join("appmanifest_440.acf"),
            app_manifest(440, "Team Fortress 2"),
        )
        .unwrap();
        // Unrelated and unreadable: reading it would fail the discovery.
        fs::write(steamapps.join("appmanifest_730.acf"), [0xFF, 0xFE, 0x00]).unwrap();

        let install = discover(&[root.to_path_buf()], &HashSet::from([374320, 814380])).unwrap();

        assert_eq!(install.apps.len(), 1);
        assert_eq!(install.apps[&374320].name, "DARK SOULS III");
        assert_eq!(
            install.apps[&374320].install_dir,
            steamapps.join("common/DARK SOULS III")
        );
        assert_eq!(install.roots, [root.to_path_buf()]);
        assert_eq!(install.libraries, [steamapps]);
    }

    fn write_file(path: &Utf8Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"art").unwrap();
    }

    fn fake_steam_root() -> TestDir {
        let root = temp_dir();
        let steamapps = root.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n}\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn finds_flat_librarycache_hero_and_blur() {
        let root = temp_dir();
        let roots = [root.to_path_buf()];
        let hero = root.join("appcache/librarycache/1245620/library_hero.jpg");
        let blur = root.join("appcache/librarycache/1245620/library_hero_blur.jpg");
        write_file(&hero);
        write_file(&blur);

        assert_eq!(
            find_hero_art(&roots, 1245620, None),
            [HeroArt {
                hero,
                blur: Some(blur)
            }]
        );
    }

    #[test]
    fn finds_hashed_subfolder_hero_one_level_deep_only() {
        let root = temp_dir();
        let roots = [root.to_path_buf()];
        // Too deep (two subfolders): must be ignored.
        let too_deep = root.join("appcache/librarycache/2622380/a1b2c3/nested/library_hero.jpg");
        write_file(&too_deep);

        assert_eq!(find_hero_art(&roots, 2622380, None), []);

        // One subfolder deep (hashed layout like Nightreign): found.
        let hashed = root.join("appcache/librarycache/2622380/d3fec208/library_hero.jpg");
        let blur = root.join("appcache/librarycache/2622380/d3fec208/library_hero_blur.jpg");
        write_file(&hashed);
        write_file(&blur);

        assert_eq!(
            find_hero_art(&roots, 2622380, None),
            [HeroArt {
                hero: hashed,
                blur: Some(blur)
            }]
        );
    }

    #[test]
    fn custom_grid_art_wins_over_librarycache_and_png_wins_over_jpg() {
        let root = temp_dir();
        let roots = [root.to_path_buf()];
        // SteamID64 = 76561198000000000 => account id = 39734272.
        let steam_id64 = "76561198000000000";
        let account_id = 39_734_272u32;

        let flat = root.join("appcache/librarycache/374320/library_hero.jpg");
        write_file(&flat);

        let custom_jpg = root.join(format!("userdata/{account_id}/config/grid/374320_hero.jpg"));
        write_file(&custom_jpg);

        let custom_png = root.join(format!("userdata/{account_id}/config/grid/374320_hero.png"));
        write_file(&custom_png);

        let heroes = |steam_id64| {
            find_hero_art(&roots, 374320, steam_id64)
                .into_iter()
                .map(|art| art.hero)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            heroes(Some(steam_id64)),
            [custom_png, custom_jpg, flat.clone()]
        );
        assert_eq!(heroes(None), [flat]);
    }
}
