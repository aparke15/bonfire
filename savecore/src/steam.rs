use crate::config::Environment;
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read},
};

/// SteamID64 of the individual account with account ID 0 in the public
/// universe; 32-bit account IDs are offsets from it.
const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

/// Steam library heroes are 1920×620 (≈ 3.10:1), while library headers are
/// 460×215 (≈ 2.14:1) and capsules are 300×450 (0.67:1). Accept only images
/// roughly 3:1 so non-hero images are ignored.
pub const HERO_ASPECT_MIN: f32 = 2.5;
pub const HERO_ASPECT_MAX: f32 = 3.7;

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

impl SteamInstall {
    /// Finds locally cached Steam library hero art for `appid` across this
    /// installation's Steam roots. See [`find_hero_art`] for the lookup order.
    pub fn find_hero_art(&self, appid: u32, steam_id64: Option<&str>) -> Option<HeroArt> {
        find_hero_art(&self.roots, appid, steam_id64)
    }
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
/// Only the manifests of `appids` are read: Steam names each one
/// `appmanifest_<appid>.acf`, so the others in a library are passed over by
/// name. A manifest whose name holds no app ID is read and judged by the ID
/// inside it.
pub fn discover(roots: &[Utf8PathBuf], appids: &HashSet<u32>) -> anyhow::Result<SteamInstall> {
    let mut found_roots = vec![];
    let mut libraries = vec![];
    for root in roots {
        let libvdf = root.join("steamapps/libraryfolders.vdf");
        if !libvdf.exists() {
            continue;
        }

        if !found_roots.contains(root) {
            found_roots.push(root.clone());
        }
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
        for entry in fs::read_dir(lib)? {
            let entry = entry?;
            let file_name = entry.file_name().to_string_lossy().to_string();

            let Some(name_id) = file_name
                .strip_prefix("appmanifest_")
                .and_then(|rest| rest.strip_suffix(".acf"))
            else {
                continue;
            };
            if name_id
                .parse::<u32>()
                .is_ok_and(|appid| !appids.contains(&appid))
            {
                continue;
            }

            let txt = fs::read_to_string(entry.path())?;

            let Some(appid) = parse_vdf_value(&txt, "appid").and_then(|s| s.parse().ok()) else {
                continue;
            };
            if !appids.contains(&appid) {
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

/// True when `(width, height)` has an aspect ratio roughly 3:1 (like Steam's
/// 1920×620 library heroes).
pub fn is_hero_aspect_ratio(width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let ratio = width as f32 / height as f32;
    (HERO_ASPECT_MIN..=HERO_ASPECT_MAX).contains(&ratio)
}

/// Finds locally cached Steam library hero art for `appid` across `roots`.
/// Uses only files the player's own Steam client has already cached on disk;
/// never performs network access.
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
/// 4. Nothing found → `None` (caller shows the plain card).
///
/// Candidate images whose PNG/JPEG header dimensions are unreadable or do not
/// match a roughly 3:1 aspect ratio ([`is_hero_aspect_ratio`]) are ignored.
/// When a `library_hero.jpg` is found in steps 2 or 3, an adjacent
/// `library_hero_blur.jpg` (192×62) with a valid aspect ratio is returned
/// alongside it as a fast placeholder.
pub fn find_hero_art(
    roots: &[Utf8PathBuf],
    appid: u32,
    steam_id64: Option<&str>,
) -> Option<HeroArt> {
    // 1. Custom grid art: userdata/<accountid>/config/grid/<appid>_hero.{png,jpg}.
    if let Some(account_id) = steam_id64.and_then(account_id_from_steam_id64) {
        let account_dir = account_id.to_string();
        for root in roots {
            let grid_dir = root.join("userdata").join(&account_dir).join("config/grid");
            for ext in ["png", "jpg"] {
                let candidate = grid_dir.join(format!("{appid}_hero.{ext}"));
                if is_valid_hero_image(&candidate) {
                    return Some(HeroArt {
                        hero: candidate,
                        blur: None,
                    });
                }
            }
        }
    }

    let appid_str = appid.to_string();

    // 2. Flat librarycache: appcache/librarycache/<appid>/library_hero.jpg.
    for root in roots {
        let app_dir = root.join("appcache/librarycache").join(&appid_str);
        if let Some(found) = library_hero_in_dir(&app_dir) {
            return Some(found);
        }
    }

    // 3. Hashed-subfolder librarycache: appcache/librarycache/<appid>/*/library_hero.jpg
    //    (one level of subfolders only).
    for root in roots {
        let app_dir = root.join("appcache/librarycache").join(&appid_str);
        let Ok(entries) = fs::read_dir(&app_dir) else {
            continue;
        };
        let mut subdirs: Vec<Utf8PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| Utf8PathBuf::from_path_buf(entry.path()).ok())
            .collect();
        subdirs.sort();
        for subdir in subdirs {
            if let Some(found) = library_hero_in_dir(&subdir) {
                return Some(found);
            }
        }
    }

    // 4. Nothing found.
    None
}

fn account_id_from_steam_id64(steam_id64: &str) -> Option<u32> {
    let id = steam_id64.trim().parse::<u64>().ok()?;
    let offset = id.checked_sub(STEAM_ID64_BASE)?;
    u32::try_from(offset).ok()
}

fn library_hero_in_dir(dir: &Utf8Path) -> Option<HeroArt> {
    let hero = dir.join("library_hero.jpg");
    if !is_valid_hero_image(&hero) {
        return None;
    }
    let blur = dir.join("library_hero_blur.jpg");
    let blur = is_valid_hero_image(&blur).then_some(blur);
    Some(HeroArt { hero, blur })
}

fn is_valid_hero_image(path: &Utf8Path) -> bool {
    if !path.is_file() {
        return false;
    }
    image_dimensions(path).is_some_and(|(w, h)| is_hero_aspect_ratio(w, h))
}

/// Reads `(width, height)` from a PNG or JPEG header without decoding the
/// image body. Returns `None` for unreadable, truncated, or unsupported files.
fn image_dimensions(path: &Utf8Path) -> Option<(u32, u32)> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut magic = [0u8; 2];
    reader.read_exact(&mut magic).ok()?;

    if magic == [0x89, b'P'] {
        read_png_dimensions(&mut reader)
    } else if magic == [0xFF, 0xD8] {
        read_jpeg_dimensions(&mut reader)
    } else {
        None
    }
}

fn read_png_dimensions(reader: &mut BufReader<File>) -> Option<(u32, u32)> {
    let mut rest = [0u8; 22];
    reader.read_exact(&mut rest).ok()?;
    // Remaining 6 bytes of the 8-byte PNG signature, then 4-byte chunk length,
    // then "IHDR", then 4-byte big-endian width and 4-byte big-endian height.
    if &rest[0..6] != b"NG\r\n\x1a\n" || &rest[10..14] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([rest[14], rest[15], rest[16], rest[17]]);
    let height = u32::from_be_bytes([rest[18], rest[19], rest[20], rest[21]]);
    Some((width, height))
}

fn read_jpeg_dimensions(reader: &mut BufReader<File>) -> Option<(u32, u32)> {
    for _ in 0..4096 {
        let mut byte = [0u8; 1];
        reader.read_exact(&mut byte).ok()?;
        if byte[0] != 0xFF {
            return None;
        }
        // Skip any fill 0xFF bytes before the marker code.
        let marker = loop {
            reader.read_exact(&mut byte).ok()?;
            if byte[0] != 0xFF {
                break byte[0];
            }
        };
        // End of image or start of scan: no SOF frame header ahead.
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        // Standalone markers with no payload length.
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let mut len_bytes = [0u8; 2];
        reader.read_exact(&mut len_bytes).ok()?;
        let length = u16::from_be_bytes(len_bytes);
        if length < 2 {
            return None;
        }
        let payload_len = usize::from(length - 2);
        if is_jpeg_sof(marker) {
            if payload_len < 5 {
                return None;
            }
            let mut sof = [0u8; 5];
            reader.read_exact(&mut sof).ok()?;
            let height = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let width = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            return Some((width, height));
        }
        reader.seek_relative(payload_len as i64).ok()?;
    }
    None
}

fn is_jpeg_sof(marker: u8) -> bool {
    matches!(
        marker,
        0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
    )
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
        .map(|(_, v)| normalize_steam_library_path(&v))
        .collect()
}

fn normalize_steam_library_path(path: &str) -> String {
    path.replace('\\', "/")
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
    use std::{fs, time::SystemTime};

    #[test]
    fn discovers_apps_from_fake_steam_root() {
        let root = unique_temp_dir("fake-steam-root");
        let steamapps = root.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n}\n",
        )
        .unwrap();
        fs::write(
            steamapps.join("appmanifest_374320.acf"),
            "\"AppState\"\n{\n  \"appid\" \"374320\"\n  \"name\" \"DARK SOULS III\"\n  \"installdir\" \"DARK SOULS III\"\n}\n",
        )
        .unwrap();

        let install = discover(std::slice::from_ref(&root), &HashSet::from([374320])).unwrap();
        let app = install.apps.get(&374320).unwrap();

        assert_eq!(install.roots, vec![root.clone()]);
        assert_eq!(app.steamapps_dir, steamapps);
        assert_eq!(app.install_dir, steamapps.join("common/DARK SOULS III"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_apps_from_secondary_libraryfolders_path() {
        let root = unique_temp_dir("fake-steam-root-secondary");
        let primary_steamapps = root.join("steamapps");
        let secondary_root = unique_temp_dir("fake-steam-secondary-library");
        let secondary_steamapps = secondary_root.join("steamapps");

        fs::create_dir_all(&primary_steamapps).unwrap();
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
            "\"AppState\"\n{\n  \"appid\" \"374320\"\n  \"name\" \"DARK SOULS III\"\n  \"installdir\" \"DARK SOULS III\"\n}\n",
        )
        .unwrap();

        let install = discover(std::slice::from_ref(&root), &HashSet::from([374320])).unwrap();
        let app = install.apps.get(&374320).unwrap();

        assert!(install.libraries.contains(&primary_steamapps));
        assert!(install.libraries.contains(&secondary_steamapps));
        assert_eq!(app.steamapps_dir, secondary_steamapps);
        assert_eq!(
            app.install_dir,
            secondary_steamapps.join("common/DARK SOULS III")
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(secondary_root).unwrap();
    }

    #[test]
    fn discovers_windows_style_secondary_library_path() {
        let root = unique_temp_dir("fake-windows-steam-root");
        let primary_steamapps = root.join("steamapps");
        let secondary_root = unique_temp_dir("fake-windows-secondary-library");
        let secondary_steamapps = secondary_root.join("steamapps");

        fs::create_dir_all(&primary_steamapps).unwrap();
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
            secondary_steamapps.join("appmanifest_1245620.acf"),
            "\"AppState\"\n{\n  \"appid\" \"1245620\"\n  \"name\" \"ELDEN RING\"\n  \"installdir\" \"ELDEN RING\"\n}\n",
        )
        .unwrap();

        let install = discover(std::slice::from_ref(&root), &HashSet::from([1245620])).unwrap();
        let app = install.apps.get(&1245620).unwrap();

        assert_eq!(app.steamapps_dir, secondary_steamapps);
        assert_eq!(
            app.install_dir,
            secondary_steamapps.join("common/ELDEN RING")
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(secondary_root).unwrap();
    }

    #[test]
    fn reads_only_the_manifests_of_the_apps_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);
        let steamapps = root.join("steamapps");
        let manifest = |appid: u32, name: &str| {
            format!(
                "\"AppState\"\n{{\n  \"appid\" \"{appid}\"\n  \"name\" \"{name}\"\n  \"installdir\" \"{name}\"\n}}\n"
            )
        };
        fs::write(
            steamapps.join("appmanifest_374320.acf"),
            manifest(374320, "DARK SOULS III"),
        )
        .unwrap();
        fs::write(
            steamapps.join("appmanifest_440.acf"),
            manifest(440, "Team Fortress 2"),
        )
        .unwrap();
        // Unrelated and unreadable: reading it would fail the discovery.
        fs::write(steamapps.join("appmanifest_730.acf"), [0xFF, 0xFE, 0x00]).unwrap();
        // A name without an app ID: read, and kept only for an app asked for.
        fs::write(
            steamapps.join("appmanifest_copy.acf"),
            manifest(1245620, "ELDEN RING"),
        )
        .unwrap();
        fs::write(
            steamapps.join("appmanifest_other.acf"),
            manifest(570, "Dota 2"),
        )
        .unwrap();

        let install = discover(
            std::slice::from_ref(&root),
            &HashSet::from([374320, 1245620, 814380]),
        )
        .unwrap();

        let mut found = install.apps.keys().copied().collect::<Vec<_>>();
        found.sort();
        assert_eq!(found, [374320, 1245620]);
        assert_eq!(install.apps[&374320].name, "DARK SOULS III");
        assert_eq!(
            install.apps[&1245620].install_dir,
            steamapps.join("common/ELDEN RING")
        );
        assert_eq!(install.libraries, [steamapps]);
    }

    fn unique_temp_dir(name: &str) -> Utf8PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Utf8PathBuf::from_path_buf(std::env::temp_dir().join(format!("savecore-{name}-{nanos}")))
            .unwrap()
    }

    fn write_png_header(path: &Utf8Path, width: u32, height: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = Vec::with_capacity(24);
        bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        fs::write(path, bytes).unwrap();
    }

    fn write_jpeg_header(path: &Utf8Path, width: u16, height: u16) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = Vec::new();
        // SOI
        bytes.extend_from_slice(&[0xFF, 0xD8]);
        // APP0 segment with a dummy payload to exercise segment skipping.
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // SOF0 with precision=8, height, width, 3 components.
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[0x03, 0x01, 0x11, 0x00]);
        // EOI
        bytes.extend_from_slice(&[0xFF, 0xD9]);
        fs::write(path, bytes).unwrap();
    }

    fn fake_steam_root(dir: &tempfile::TempDir) -> Utf8PathBuf {
        let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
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
    fn aspect_ratio_accepts_heroes_and_rejects_headers_and_capsules() {
        assert!(is_hero_aspect_ratio(1920, 620));
        assert!(is_hero_aspect_ratio(3840, 1240));
        assert!(is_hero_aspect_ratio(192, 62));
        assert!(is_hero_aspect_ratio(300, 100));

        assert!(!is_hero_aspect_ratio(0, 620));
        assert!(!is_hero_aspect_ratio(1920, 0));
        assert!(!is_hero_aspect_ratio(460, 215)); // header.jpg (~2.14:1)
        assert!(!is_hero_aspect_ratio(300, 450)); // library_600x900.jpg
        assert!(!is_hero_aspect_ratio(1920, 1080)); // 16:9
        assert!(!is_hero_aspect_ratio(32, 32)); // icon
        assert!(!is_hero_aspect_ratio(1000, 100)); // 10:1 banner
    }

    #[test]
    fn finds_flat_librarycache_hero_and_blur() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);
        let hero = root.join("appcache/librarycache/1245620/library_hero.jpg");
        let blur = root.join("appcache/librarycache/1245620/library_hero_blur.jpg");
        write_jpeg_header(&hero, 1920, 620);
        write_jpeg_header(&blur, 192, 62);

        let install = discover(std::slice::from_ref(&root), &HashSet::new()).unwrap();
        let found = install.find_hero_art(1245620, None).unwrap();
        assert_eq!(found.hero, hero);
        assert_eq!(found.blur, Some(blur));
    }

    #[test]
    fn finds_hashed_subfolder_hero_one_level_deep_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);
        // Too deep (two subfolders): must be ignored.
        let too_deep = root.join("appcache/librarycache/2622380/a1b2c3/nested/library_hero.jpg");
        write_jpeg_header(&too_deep, 1920, 620);

        let install = discover(std::slice::from_ref(&root), &HashSet::new()).unwrap();
        assert_eq!(install.find_hero_art(2622380, None), None);

        // One subfolder deep (hashed layout like Nightreign): found.
        let hashed = root.join("appcache/librarycache/2622380/d3fec208/library_hero.jpg");
        let blur = root.join("appcache/librarycache/2622380/d3fec208/library_hero_blur.jpg");
        write_jpeg_header(&hashed, 1920, 620);
        write_jpeg_header(&blur, 192, 62);

        let found = install.find_hero_art(2622380, None).unwrap();
        assert_eq!(found.hero, hashed);
        assert_eq!(found.blur, Some(blur));
    }

    #[test]
    fn custom_grid_art_wins_over_librarycache_and_png_wins_over_jpg() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);
        // SteamID64 = 76561198000000000 => account id = 39734272.
        let steam_id64 = "76561198000000000";
        let account_id = 39_734_272u32;

        let flat = root.join("appcache/librarycache/374320/library_hero.jpg");
        write_jpeg_header(&flat, 1920, 620);

        let custom_jpg = root.join(format!("userdata/{account_id}/config/grid/374320_hero.jpg"));
        write_jpeg_header(&custom_jpg, 1920, 620);

        let install = discover(std::slice::from_ref(&root), &HashSet::new()).unwrap();
        // Without a Steam ID, flat librarycache wins.
        assert_eq!(install.find_hero_art(374320, None).unwrap().hero, flat);
        // With the Steam ID, custom grid jpg beats flat librarycache.
        let found = install.find_hero_art(374320, Some(steam_id64)).unwrap();
        assert_eq!(found.hero, custom_jpg);
        assert_eq!(found.blur, None);

        // Custom grid png beats custom grid jpg.
        let custom_png = root.join(format!("userdata/{account_id}/config/grid/374320_hero.png"));
        write_png_header(&custom_png, 1920, 620);
        let found = install.find_hero_art(374320, Some(steam_id64)).unwrap();
        assert_eq!(found.hero, custom_png);
        assert_eq!(found.blur, None);
    }

    #[test]
    fn returns_none_when_no_hero_cached() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);
        // Only a header and icon exist, no library_hero.jpg (common in Steam).
        write_jpeg_header(
            &root.join("appcache/librarycache/1888160/header.jpg"),
            460,
            215,
        );
        write_jpeg_header(
            &root.join("appcache/librarycache/1888160/deadbeef.jpg"),
            32,
            32,
        );

        let install = discover(std::slice::from_ref(&root), &HashSet::new()).unwrap();
        assert_eq!(install.find_hero_art(1888160, None), None);
        assert_eq!(install.find_hero_art(999999, None), None);
    }

    #[test]
    fn ignores_hero_images_with_wrong_aspect_ratio_or_corrupt_header() {
        let dir = tempfile::tempdir().unwrap();
        let root = fake_steam_root(&dir);

        // Square image named library_hero.jpg (1:1).
        write_jpeg_header(
            &root.join("appcache/librarycache/100/library_hero.jpg"),
            512,
            512,
        );
        // Header-ratio PNG in custom grid art (460x215 ≈ 2.14:1).
        write_png_header(
            &root.join("userdata/39734272/config/grid/200_hero.png"),
            460,
            215,
        );
        // Corrupt/non-image file.
        let corrupt = root.join("appcache/librarycache/300/library_hero.jpg");
        fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
        fs::write(&corrupt, b"not an image").unwrap();

        let install = discover(std::slice::from_ref(&root), &HashSet::new()).unwrap();
        assert_eq!(install.find_hero_art(100, None), None);
        assert_eq!(install.find_hero_art(200, Some("76561198000000000")), None);
        assert_eq!(install.find_hero_art(300, None), None);
    }
}
