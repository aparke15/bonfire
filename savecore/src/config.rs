//! Settings resolution.
//!
//! Precedence, highest first: explicit overrides (CLI flags, UI), the
//! `soft_souls_steam_root` environment variable (Steam root only), the config
//! file, then platform defaults. Everything read from the process environment
//! goes through [`Environment`], so tests can supply their own.

use crate::snapshot::SnapshotKind;
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs};

pub const STEAM_ROOT_ENV: &str = "soft_souls_steam_root";
const APP_DIR_NAME: &str = "soft-souls";
const CONFIG_FILE_NAME: &str = "config.toml";
const BACKUPS_DIR_NAME: &str = "backups";

/// The host operating system, as far as save locations care. Maps to the
/// `windows` / `linux` keys of a manifest's save locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
}

impl Os {
    /// The OS this binary was built for.
    pub fn host() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

impl Default for Os {
    fn default() -> Self {
        Self::host()
    }
}

/// Facts about the host, captured once from the process environment by
/// [`Environment::from_process`]. None of them change while the app runs;
/// tests build their own.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// Directory holding `config.toml` when no explicit config path is given.
    pub config_dir: Option<Utf8PathBuf>,
    /// Directory holding the default `backups/` root.
    pub data_dir: Option<Utf8PathBuf>,
    /// Value of `soft_souls_steam_root`.
    pub steam_root: Option<String>,
    /// Base for relative override paths.
    pub current_dir: Option<Utf8PathBuf>,
    /// Which of the manifest's save locations apply.
    pub os: Os,
    /// Every process environment variable, for `%VAR%` in save locations.
    pub vars: HashMap<String, String>,
    /// The user's home directory, for `~`.
    pub home_dir: Option<Utf8PathBuf>,
    /// The user's Documents known folder, for `%Documents%`. It follows
    /// OneDrive and other redirection, unlike `%USERPROFILE%/Documents`.
    pub documents_dir: Option<Utf8PathBuf>,
    /// Where Steam is usually installed, used when no Steam root is set:
    /// the registry and `Program Files` on Windows, the native, legacy and
    /// Flatpak locations under the home directory on Linux.
    pub steam_roots: Vec<Utf8PathBuf>,
}

impl Environment {
    /// Reads the real environment: platform config/data directories
    /// (`~/.config/soft-souls`, `~/.local/share/soft-souls` on Linux;
    /// `%APPDATA%\soft-souls\config`, `%LOCALAPPDATA%\soft-souls\data` on
    /// Windows), the Steam root variable, the working directory, every
    /// environment variable, the home and Documents folders and the default
    /// Steam roots.
    pub fn from_process() -> Self {
        let dirs = directories::ProjectDirs::from("", "", APP_DIR_NAME);
        let user_dirs = directories::UserDirs::new();
        let utf8 = |path: &std::path::Path| Utf8PathBuf::from_path_buf(path.to_path_buf()).ok();
        let mut env = Self {
            config_dir: dirs.as_ref().and_then(|dirs| utf8(dirs.config_dir())),
            data_dir: dirs.as_ref().and_then(|dirs| utf8(dirs.data_local_dir())),
            steam_root: std::env::var(STEAM_ROOT_ENV).ok().filter(|v| !v.is_empty()),
            current_dir: std::env::current_dir().ok().and_then(|dir| utf8(&dir)),
            os: Os::host(),
            vars: std::env::vars().collect(),
            home_dir: user_dirs.as_ref().and_then(|dirs| utf8(dirs.home_dir())),
            documents_dir: user_dirs
                .as_ref()
                .and_then(|dirs| dirs.document_dir())
                .and_then(utf8),
            steam_roots: Vec::new(),
        };
        env.steam_roots = crate::steam::default_roots(&env);
        env
    }

    /// The value of an environment variable. Names are case-insensitive on
    /// Windows, as they are there.
    pub fn var(&self, name: &str) -> Option<&str> {
        match self.os {
            Os::Windows => self
                .vars
                .iter()
                .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value)),
            Os::Linux => self.vars.get(name),
        }
        .map(String::as_str)
    }

    /// Replaces a leading `~` (alone, or before a path separator) with the
    /// home directory. Without a home directory the path is left as is.
    pub fn expand_tilde(&self, path: &str) -> String {
        let Some(home) = &self.home_dir else {
            return path.to_string();
        };
        match path.strip_prefix('~') {
            Some("") => home.to_string(),
            Some(rest) if rest.starts_with('/') || rest.starts_with('\\') => {
                format!("{home}{rest}")
            }
            _ => path.to_string(),
        }
    }
}

/// Explicit settings from the caller. Relative paths resolve against the
/// working directory.
#[derive(Debug, Clone, Default)]
pub struct SettingsOverrides {
    pub config_path: Option<Utf8PathBuf>,
    pub backup_root: Option<Utf8PathBuf>,
    pub steam_root: Option<Utf8PathBuf>,
}

/// Fully resolved settings. All paths are absolute when the environment
/// provides a working directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub config_path: Option<Utf8PathBuf>,
    pub config_loaded: bool,
    pub backup_root: Utf8PathBuf,
    pub steam_root_override: Option<Utf8PathBuf>,
    /// The user's game manifest override file: `paths.manifests` from the
    /// config file, else `games.json` next to the config file. Only read if
    /// it exists (a configured path must exist).
    pub manifests_path: Option<Utf8PathBuf>,
    pub retention: Retention,
}

/// How many snapshots of each automatic kind to keep per game (config
/// section `[retention]`). `0` keeps all of that kind. Manual snapshots are
/// never pruned, and neither are labeled or filed snapshots or the current
/// quicksave. `trash_days`: how long deleted snapshots stay in the trash
/// (`0` keeps them until the trash is emptied by hand).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Retention {
    pub quick: u32,
    pub auto: u32,
    pub safety: u32,
    pub trash_days: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            quick: 10,
            auto: 20,
            safety: 10,
            trash_days: 30,
        }
    }
}

impl Retention {
    /// The number of snapshots of `kind` to keep; `None` means all.
    pub fn keep(&self, kind: SnapshotKind) -> Option<usize> {
        let count = match kind {
            SnapshotKind::Manual => return None,
            SnapshotKind::Quick => self.quick,
            SnapshotKind::Auto => self.auto,
            SnapshotKind::Safety => self.safety,
        };
        (count > 0).then_some(count as usize)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    paths: ConfigPaths,
    #[serde(default)]
    retention: Retention,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ConfigPaths {
    backup_root: Option<String>,
    steam_root_override: Option<String>,
    manifests: Option<String>,
}

pub fn resolve_settings(
    overrides: SettingsOverrides,
    env: &Environment,
) -> anyhow::Result<Settings> {
    let config_path = overrides
        .config_path
        .map(|path| absolutize(&path, env.current_dir.as_deref()))
        .or_else(|| {
            env.config_dir
                .as_ref()
                .map(|dir| dir.join(CONFIG_FILE_NAME))
        });
    let config = match &config_path {
        Some(path) if path.is_file() => Some(load_config(path)?),
        _ => None,
    };
    let config_base = config_path.as_ref().and_then(|path| path.parent());
    let from_config = |value: &Option<String>| {
        value
            .as_deref()
            .map(|value| absolutize(Utf8Path::new(&env.expand_tilde(value)), config_base))
    };
    let paths = config.as_ref().map(|config| &config.paths);

    let backup_root = overrides
        .backup_root
        .map(|path| absolutize(&path, env.current_dir.as_deref()))
        .or_else(|| paths.and_then(|paths| from_config(&paths.backup_root)))
        .or_else(|| env.data_dir.as_ref().map(|dir| dir.join(BACKUPS_DIR_NAME)))
        .context("no backup root: set paths.backup_root in the config file")?;
    let steam_root_override = overrides
        .steam_root
        .map(|path| absolutize(&path, env.current_dir.as_deref()))
        .or_else(|| {
            env.steam_root.as_deref().map(|root| {
                absolutize(
                    Utf8Path::new(&env.expand_tilde(root)),
                    env.current_dir.as_deref(),
                )
            })
        })
        .or_else(|| paths.and_then(|paths| from_config(&paths.steam_root_override)));
    let manifests_path = match paths.and_then(|paths| from_config(&paths.manifests)) {
        Some(path) if !path.is_file() => bail!(
            "paths.manifests in {} points at {path}, which is not a file",
            config_path
                .as_deref()
                .map_or("the config file".into(), |p| p.to_string())
        ),
        Some(path) => Some(path),
        None => config_base.map(|dir| dir.join(crate::manifest::OVERRIDE_FILE_NAME)),
    };

    Ok(Settings {
        config_loaded: config.is_some(),
        config_path,
        backup_root,
        steam_root_override,
        manifests_path,
        retention: config
            .as_ref()
            .map_or_else(Retention::default, |config| config.retention),
    })
}

fn load_config(path: &Utf8Path) -> anyhow::Result<ConfigFile> {
    let text = fs::read_to_string(path).with_context(|| format!("failed to read config {path}"))?;
    toml::from_str(&text).with_context(|| format!("failed to parse config {path}"))
}

fn absolutize(path: &Utf8Path, base: Option<&Utf8Path>) -> Utf8PathBuf {
    match base {
        Some(base) if path.is_relative() => base.join(path),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_in(dir: &Utf8Path) -> Environment {
        Environment {
            config_dir: Some(dir.join("config")),
            data_dir: Some(dir.join("data")),
            steam_root: None,
            current_dir: Some(dir.join("cwd")),
            ..Default::default()
        }
    }

    fn write_config(dir: &Utf8Path, contents: &str) -> Utf8PathBuf {
        let path = dir.join("config").join("config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn defaults_come_from_environment_dirs() {
        let temp = crate::test_support::temp_dir();
        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();

        assert!(!settings.config_loaded);
        assert_eq!(settings.config_path, Some(temp.join("config/config.toml")));
        assert_eq!(settings.backup_root, temp.join("data/backups"));
        assert_eq!(settings.steam_root_override, None);
        assert_eq!(
            settings.manifests_path,
            Some(temp.join("config/games.json"))
        );
    }

    #[test]
    fn configured_manifest_path_resolves_and_must_exist() {
        let temp = crate::test_support::temp_dir();
        write_config(&temp, "[paths]\nmanifests = \"my-games.json\"\n");

        let err = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap_err();
        assert!(format!("{err:#}").contains("paths.manifests"), "{err:#}");
        assert!(format!("{err:#}").contains("my-games.json"), "{err:#}");

        fs::write(temp.join("config/my-games.json"), "[]").unwrap();
        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();
        assert_eq!(
            settings.manifests_path,
            Some(temp.join("config/my-games.json"))
        );
    }

    #[test]
    fn config_paths_resolve_relative_to_config_file() {
        let temp = crate::test_support::temp_dir();
        // Built from the temp dir so it is absolute on Windows too, where
        // `/opt/steam` has no drive and counts as relative.
        let steam = temp.join("opt/steam");
        write_config(
            &temp,
            &format!("[paths]\nbackup_root = \"saves\"\nsteam_root_override = '{steam}'\n"),
        );

        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();

        assert!(settings.config_loaded);
        assert_eq!(settings.backup_root, temp.join("config/saves"));
        assert_eq!(settings.steam_root_override, Some(steam));
    }

    #[test]
    fn env_steam_root_beats_config_and_overrides_beat_both() {
        let temp = crate::test_support::temp_dir();
        write_config(
            &temp,
            "[paths]\nbackup_root = \"/b/config\"\nsteam_root_override = \"/s/config\"\n",
        );
        let mut env = env_in(&temp);
        env.steam_root = Some(temp.join("s/env").into_string());

        let settings = resolve_settings(SettingsOverrides::default(), &env).unwrap();
        assert_eq!(settings.steam_root_override, Some(temp.join("s/env")));

        let settings = resolve_settings(
            SettingsOverrides {
                config_path: None,
                backup_root: Some("rel-backups".into()),
                steam_root: Some(temp.join("s/flag")),
            },
            &env,
        )
        .unwrap();
        assert_eq!(settings.backup_root, temp.join("cwd/rel-backups"));
        assert_eq!(settings.steam_root_override, Some(temp.join("s/flag")));
    }

    #[test]
    fn explicit_config_path_is_used() {
        let temp = crate::test_support::temp_dir();
        let path = temp.join("elsewhere.toml");
        let backup_root = temp.join("b/explicit");
        fs::write(&path, format!("[paths]\nbackup_root = '{backup_root}'\n")).unwrap();

        let settings = resolve_settings(
            SettingsOverrides {
                config_path: Some(path.clone()),
                ..Default::default()
            },
            &env_in(&temp),
        )
        .unwrap();

        assert_eq!(settings.config_path, Some(path));
        assert_eq!(settings.backup_root, backup_root);
    }

    #[test]
    fn malformed_config_names_the_file() {
        let temp = crate::test_support::temp_dir();
        let path = write_config(&temp, "[paths\nbackup_root = true\n");

        let err = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap_err();

        assert!(format!("{err:#}").contains("failed to parse config"));
        assert!(format!("{err:#}").contains(path.as_str()));
    }

    #[test]
    fn retention_defaults_and_overrides() {
        let temp = crate::test_support::temp_dir();
        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();
        assert_eq!(settings.retention, Retention::default());
        assert_eq!(settings.retention.keep(SnapshotKind::Quick), Some(10));
        assert_eq!(settings.retention.keep(SnapshotKind::Manual), None);

        write_config(&temp, "[retention]\nauto = 5\nsafety = 0\n");
        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();
        assert_eq!(
            settings.retention,
            Retention {
                quick: 10,
                auto: 5,
                safety: 0,
                trash_days: 30,
            }
        );
        assert_eq!(settings.retention.keep(SnapshotKind::Safety), None);
    }

    #[test]
    fn unknown_retention_keys_are_rejected() {
        let temp = crate::test_support::temp_dir();
        write_config(&temp, "[retention]\nmanual = 3\n");
        let err = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap_err();
        assert!(format!("{err:#}").contains("manual"), "{err:#}");
    }

    #[test]
    fn variables_are_case_insensitive_only_on_windows() {
        let mut env = Environment {
            os: Os::Windows,
            vars: HashMap::from([("APPDATA".into(), "C:/Roaming".into())]),
            ..Default::default()
        };
        assert_eq!(env.var("AppData"), Some("C:/Roaming"));

        env.os = Os::Linux;
        assert_eq!(env.var("AppData"), None);
        assert_eq!(env.var("APPDATA"), Some("C:/Roaming"));
    }

    #[test]
    fn tilde_expands_from_the_environment_home() {
        let mut env = Environment {
            home_dir: Some("/home/test".into()),
            ..Default::default()
        };
        assert_eq!(env.expand_tilde("~"), "/home/test");
        assert_eq!(env.expand_tilde("~/saves"), "/home/test/saves");
        assert_eq!(env.expand_tilde("~\\saves"), "/home/test\\saves");
        assert_eq!(env.expand_tilde("~other/saves"), "~other/saves");
        assert_eq!(env.expand_tilde("a/~/b"), "a/~/b");

        env.home_dir = None;
        assert_eq!(env.expand_tilde("~/saves"), "~/saves");
    }

    #[test]
    fn unknown_sections_are_ignored() {
        let temp = crate::test_support::temp_dir();
        write_config(&temp, "[backup]\ncompression = \"deflate\"\n");

        let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();
        assert!(settings.config_loaded);
    }
}
