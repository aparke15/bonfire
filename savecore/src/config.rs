//! The config file (`config.toml`, through [`ConfigDocument`]) and settings
//! resolution.
//!
//! Precedence, highest first: explicit overrides (CLI flags, UI), the
//! `soft_souls_steam_root` environment variable (Steam root only), the config
//! file, then platform defaults. Everything read from the process environment
//! goes through [`Environment`], so tests can supply their own.

use crate::{atomic::atomic_write, snapshot::SnapshotKind};
use anyhow::{Context as _, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
};
use toml_edit::{DocumentMut, Item, Table, TableLike};

pub const STEAM_ROOT_ENV: &str = "soft_souls_steam_root";
// From the app's first name, Soft Souls Saver. Renaming it would lose sight of
// existing backups and settings.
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
    /// The Steam account to use per game (`[steam_ids]`): game slug to
    /// SteamID64. Applied when a request names no account.
    pub steam_ids: BTreeMap<String, String>,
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

/// The typed view of the sections of `config.toml` that the core owns:
/// `[paths]`, `[retention]` and `[steam_ids]`. Other top-level tables (such
/// as the desktop app's `[app]`) are allowed and left to their owners; read
/// them through [`ConfigDocument::table`].
///
/// To add a core section: add a field here, write it in
/// [`ConfigDocument::set_core`] and list it in [`CORE_SECTIONS`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CoreConfig {
    pub paths: ConfigPaths,
    pub retention: Retention,
    /// `[steam_ids]`: which Steam account's save is the user's, per game
    /// that has several (game slug to SteamID64). A request without a
    /// `steam_id64` uses the game's entry.
    ///
    /// Older configs kept this as `[app].steam_ids`; it is read from there
    /// while `[steam_ids]` is missing, and moved by the next
    /// [`ConfigDocument::set_core`].
    pub steam_ids: BTreeMap<String, String>,
}

/// The top-level tables the core owns.
const CORE_SECTIONS: [&str; 3] = ["paths", "retention", "steam_ids"];
/// Where older configs kept `[steam_ids]`: a key of this table.
const LEGACY_STEAM_IDS_TABLE: &str = "app";
const STEAM_IDS: &str = "steam_ids";

/// `[paths]`, as written in the file (unresolved: `~` and relative paths are
/// expanded by [`resolve_settings`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ConfigPaths {
    pub backup_root: Option<String>,
    pub steam_root_override: Option<String>,
    pub manifests: Option<String>,
}

/// `config.toml` as an editable document. The single owner of the file:
/// it loads it, gives the typed [`CoreConfig`] view of the core sections,
/// gives raw access to every other table, and saves it back atomically,
/// keeping the user's comments and formatting.
#[derive(Debug, Clone)]
pub struct ConfigDocument {
    path: Utf8PathBuf,
    doc: DocumentMut,
    /// Whether the core sections read back when the file was loaded, and
    /// their text then: [`save`](Self::save) may write a document whose core
    /// was already invalid, as long as those sections are as they were.
    loaded_core_ok: bool,
    loaded_core_text: String,
}

impl ConfigDocument {
    /// Reads `path`. A missing file is an empty document; a TOML syntax
    /// error is an error.
    pub fn load(path: &Utf8Path) -> anyhow::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("failed to read config {path}"));
            }
        };
        let doc = text
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse config {path}"))?;
        let mut document = Self {
            path: path.to_path_buf(),
            doc,
            loaded_core_ok: false,
            loaded_core_text: String::new(),
        };
        document.loaded_core_ok = document.core().is_ok();
        document.loaded_core_text = document.core_text();
        Ok(document)
    }

    /// The file this document was loaded from and saves to.
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }

    /// The core sections, typed. A wrong value or an unknown key under
    /// `[retention]` is an error that names the key, such as
    /// `retention.quick: invalid type: string "ten", expected u32`.
    ///
    /// Without a `[steam_ids]` table, the Steam accounts come from the older
    /// `[app].steam_ids`. Every account must be a SteamID64.
    pub fn core(&self) -> anyhow::Result<CoreConfig> {
        self.read_core()
            .with_context(|| format!("failed to parse config {}", self.path))
    }

    fn read_core(&self) -> anyhow::Result<CoreConfig> {
        let mut core: CoreConfig = toml_edit::de::from_document(self.doc.clone())
            .map_err(|error| anyhow!(describe_de_error(&error)))?;
        let mut key = STEAM_IDS.to_string();
        if self.doc.get(STEAM_IDS).is_none()
            && let Some(legacy) = self.legacy_steam_ids()
        {
            key = format!("{LEGACY_STEAM_IDS_TABLE}.{STEAM_IDS}");
            let table = legacy
                .as_table_like()
                .ok_or_else(|| anyhow!("{key}: expected a table"))?;
            core.steam_ids = table
                .iter()
                .map(|(game, id)| match id.as_str() {
                    Some(id) => Ok((game.to_string(), id.to_string())),
                    None => bail!("{key}.{game}: expected a string"),
                })
                .collect::<anyhow::Result<_>>()?;
        }
        for (game, id) in &core.steam_ids {
            crate::resolve::parse_steam_id64(id)
                .map_err(|error| anyhow!("{key}.{game}: {error}"))?;
        }
        Ok(core)
    }

    /// `[app].steam_ids`, where older configs kept `[steam_ids]`.
    fn legacy_steam_ids(&self) -> Option<&Item> {
        self.doc
            .get(LEGACY_STEAM_IDS_TABLE)
            .and_then(Item::as_table_like)
            .and_then(|app| app.get(STEAM_IDS))
    }

    /// Writes `config` into the core sections. Only keys whose value
    /// changes are written, and an existing value keeps its comments and
    /// spacing. An empty (or `None`) path removes its key, so the core falls
    /// back to its default. The Steam accounts are always written to
    /// `[steam_ids]`, and the older `[app].steam_ids` is removed.
    pub fn set_core(&mut self, config: &CoreConfig) {
        let current = self.core().ok();
        let current_paths = current.as_ref().map(|current| &current.paths);
        let current_retention = current.as_ref().map(|current| &current.retention);

        let paths = &config.paths;
        for (key, new, old) in [
            (
                "backup_root",
                &paths.backup_root,
                current_paths.map(|p| &p.backup_root),
            ),
            (
                "steam_root_override",
                &paths.steam_root_override,
                current_paths.map(|p| &p.steam_root_override),
            ),
            (
                "manifests",
                &paths.manifests,
                current_paths.map(|p| &p.manifests),
            ),
        ] {
            if old == Some(new) {
                continue;
            }
            match new
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                Some(text) => set_value(self.section_mut("paths"), key, text),
                None => {
                    if let Some(paths) = self.doc.get_mut("paths").and_then(Item::as_table_like_mut)
                    {
                        paths.remove(key);
                    }
                }
            }
        }

        let retention = &config.retention;
        for (key, new, old) in [
            ("quick", retention.quick, current_retention.map(|r| r.quick)),
            ("auto", retention.auto, current_retention.map(|r| r.auto)),
            (
                "safety",
                retention.safety,
                current_retention.map(|r| r.safety),
            ),
            (
                "trash_days",
                retention.trash_days,
                current_retention.map(|r| r.trash_days),
            ),
        ] {
            if old != Some(new) {
                set_value(self.section_mut("retention"), key, i64::from(new));
            }
        }

        self.set_steam_ids(&config.steam_ids);
    }

    /// Writes `[steam_ids]` and removes `[app].steam_ids`. No table is added
    /// when there are no accounts to write.
    fn set_steam_ids(&mut self, ids: &BTreeMap<String, String>) {
        if let Some(app) = self
            .doc
            .get_mut(LEGACY_STEAM_IDS_TABLE)
            .and_then(Item::as_table_like_mut)
        {
            app.remove(STEAM_IDS);
        }
        if ids.is_empty() && self.doc.get(STEAM_IDS).is_none() {
            return;
        }
        let table = self.section_mut(STEAM_IDS);
        let stale = table
            .iter()
            .map(|(game, _)| game.to_string())
            .filter(|game| !ids.contains_key(game))
            .collect::<Vec<_>>();
        for game in stale {
            table.remove(&game);
        }
        for (game, id) in ids {
            set_value(table, game, id.trim());
        }
    }

    /// A table that isn't a core section, such as `[app]`; `None` if the
    /// document has no such table.
    pub fn table(&self, name: &str) -> Option<&Table> {
        self.doc.get(name).and_then(Item::as_table)
    }

    /// A table that isn't a core section, created if missing. An inline
    /// table under that name becomes a standard one; any other value is
    /// replaced by an empty table. Core sections go through
    /// [`set_core`](Self::set_core) instead.
    pub fn table_mut(&mut self, name: &str) -> &mut Table {
        let item = self.doc.entry(name).or_insert_with(toml_edit::table);
        if !item.is_table() {
            *item = match std::mem::take(item) {
                Item::Value(toml_edit::Value::InlineTable(inline)) => {
                    Item::Table(inline.into_table())
                }
                _ => toml_edit::table(),
            };
        }
        item.as_table_mut().expect("just made it a table")
    }

    /// Writes the document to its file atomically.
    ///
    /// Never turns a file the core can load into one it can't: if the core
    /// sections don't read back through [`core`](Self::core), this refuses
    /// and leaves the file as it was, unless they were already invalid when
    /// the file was loaded and haven't been touched since. That way a
    /// frontend can still save its own table next to a core value the user
    /// has yet to fix, and that value is written back exactly as it was.
    pub fn save(&self) -> anyhow::Result<()> {
        if let Err(error) = self.core()
            && (self.loaded_core_ok || self.core_text() != self.loaded_core_text)
        {
            return Err(error.context("refusing to save a config the core can't load"));
        }
        atomic_write(&self.path, self.doc.to_string().as_bytes())
    }

    /// The core sections as written (and `[app].steam_ids`, which the core
    /// reads too), to tell whether they changed.
    fn core_text(&self) -> String {
        CORE_SECTIONS
            .iter()
            .map(|name| self.doc.get(name))
            .chain([self.legacy_steam_ids()])
            .map(|item| item.map(Item::to_string).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A core section to write into, created if missing.
    fn section_mut(&mut self, name: &str) -> &mut dyn TableLike {
        let item = self.doc.entry(name).or_insert_with(toml_edit::table);
        if !item.is_table_like() {
            *item = toml_edit::table();
        }
        item.as_table_like_mut().expect("just made it a table")
    }
}

/// `toml_edit` puts the key path on a line of its own (``in `a.b` ``);
/// this puts it first, as `a.b: message`.
fn describe_de_error(error: &toml_edit::de::Error) -> String {
    let text = error.to_string();
    let text = text.trim_end();
    match text.rsplit_once("\nin `") {
        Some((message, keys)) => format!("{}: {message}", keys.trim_end_matches('`')),
        None => text.to_string(),
    }
}

/// Sets `key` in `table`, keeping the comments and spacing around an
/// existing value and leaving it untouched when it doesn't change. Used for
/// the core sections, and by frontends for their own tables.
pub fn set_value(table: &mut dyn TableLike, key: &str, new: impl Into<toml_edit::Value>) {
    let mut new = new.into();
    if let Some(existing) = table.get_mut(key).and_then(Item::as_value_mut) {
        if existing.to_string().trim() == new.to_string().trim() {
            return;
        }
        *new.decor_mut() = existing.decor().clone();
        *existing = new;
        return;
    }
    table.insert(key, toml_edit::value(new));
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
        Some(path) if path.is_file() => Some(ConfigDocument::load(path)?.core()?),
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
        steam_ids: config.map(|config| config.steam_ids).unwrap_or_default(),
    })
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

    mod config_document {
        use super::*;

        fn doc_with(contents: &str) -> (crate::test_support::TestDir, Utf8PathBuf, ConfigDocument) {
            let temp = crate::test_support::temp_dir();
            let path = write_config(&temp, contents);
            let doc = ConfigDocument::load(&path).unwrap();
            (temp, path, doc)
        }

        #[test]
        fn missing_file_loads_as_empty() {
            let temp = crate::test_support::temp_dir();
            let doc = ConfigDocument::load(&temp.join("nope/config.toml")).unwrap();
            assert_eq!(doc.core().unwrap(), CoreConfig::default());
            assert!(doc.table("app").is_none());
        }

        #[test]
        fn syntax_error_fails_to_load() {
            let temp = crate::test_support::temp_dir();
            let path = write_config(&temp, "[paths\n");
            let err = ConfigDocument::load(&path).unwrap_err();
            assert!(
                format!("{err:#}").contains("failed to parse config"),
                "{err:#}"
            );
        }

        #[test]
        fn set_core_round_trip_keeps_comments_and_formatting() {
            let original = "# my settings\n[paths]\nbackup_root   =   \"~/saves\"   # keep this\nmanifests = 'games.json'\n\n[retention]\n# quick slots\nquick = 10 # ten\n";
            let (_temp, path, mut doc) = doc_with(original);
            let mut core = doc.core().unwrap();
            assert_eq!(core.paths.backup_root.as_deref(), Some("~/saves"));
            core.paths.steam_root_override = Some("/mnt/steam".into());
            core.retention.quick = 3;
            doc.set_core(&core);
            doc.save().unwrap();

            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("# my settings\n"), "{text}");
            assert!(
                text.contains("backup_root   =   \"~/saves\"   # keep this\n"),
                "{text}"
            );
            assert!(text.contains("manifests = 'games.json'\n"), "{text}");
            assert!(text.contains("# quick slots\nquick = 3 # ten\n"), "{text}");
            assert_eq!(ConfigDocument::load(&path).unwrap().core().unwrap(), core);
        }

        #[test]
        fn unchanged_values_stay_byte_for_byte() {
            let original = "[paths]\nbackup_root = \"x\"  # here\n\n[retention]\nquick=0x0A\n";
            let (_temp, path, mut doc) = doc_with(original);
            let core = doc.core().unwrap();
            doc.set_core(&core);
            doc.save().unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }

        #[test]
        fn set_core_adds_nothing_for_defaults() {
            let (_temp, path, mut doc) = doc_with("[app]\nsounds = false\n");
            doc.set_core(&CoreConfig::default());
            doc.save().unwrap();
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "[app]\nsounds = false\n"
            );
        }

        #[test]
        fn empty_path_removes_its_key() {
            let (_temp, _path, mut doc) = doc_with("[paths]\nbackup_root = \"/x\"\n");
            let mut core = doc.core().unwrap();
            core.paths.backup_root = Some("  ".into());
            doc.set_core(&core);
            assert_eq!(doc.core().unwrap().paths.backup_root, None);
            assert!(!doc.doc.to_string().contains("backup_root"));
        }

        #[test]
        fn invalid_value_names_its_key() {
            let (_temp, path, doc) = doc_with("[retention]\nquick = \"ten\"\n");
            let err = format!("{:#}", doc.core().unwrap_err());
            assert!(err.contains("retention.quick: "), "{err}");
            assert!(err.contains("failed to parse config"), "{err}");
            assert!(err.contains(path.as_str()), "{err}");
        }

        #[test]
        fn save_refuses_an_invalid_document_and_leaves_the_file() {
            let original = "[retention]\nquick = 5\n";
            let (_temp, path, mut doc) = doc_with(original);
            doc.table_mut("retention")["quick"] = toml_edit::value("ten");

            let err = format!("{:#}", doc.save().unwrap_err());
            assert!(err.contains("retention.quick"), "{err}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            assert!(!path.with_file_name("config.toml.partial").exists());
        }

        #[test]
        fn save_keeps_a_core_error_that_was_there_when_loaded() {
            let (_temp, path, mut doc) = doc_with("[retention]\nquick = \"ten\" # oops\n");
            assert!(doc.core().is_err());
            doc.table_mut("app")["sounds"] = toml_edit::value(false);
            doc.save().unwrap();
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "[retention]\nquick = \"ten\" # oops\n\n[app]\nsounds = false\n"
            );
        }

        #[test]
        fn save_refuses_to_change_core_sections_that_are_invalid() {
            let original = "[retention]\nquick = \"ten\"\n";
            let (_temp, path, mut doc) = doc_with(original);
            doc.table_mut("retention")["auto"] = toml_edit::value(3);
            assert!(doc.save().is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }

        const ID_A: &str = "76561198000000000";
        const ID_B: &str = "76561198000000001";

        #[test]
        fn steam_ids_are_read() {
            let (_temp, _path, doc) = doc_with(&format!(
                "[steam_ids]\nds3 = \"{ID_A}\"\nelden-ring = '{ID_B}'\n"
            ));
            assert_eq!(
                doc.core().unwrap().steam_ids,
                BTreeMap::from([
                    ("ds3".into(), ID_A.into()),
                    ("elden-ring".into(), ID_B.into()),
                ])
            );
        }

        #[test]
        fn app_steam_ids_are_read_only_while_steam_ids_is_missing() {
            let legacy = format!("[app]\nsounds = false\n[app.steam_ids]\nds3 = \"{ID_A}\"\n");
            let (_temp, _path, doc) = doc_with(&legacy);
            assert_eq!(
                doc.core().unwrap().steam_ids,
                BTreeMap::from([("ds3".into(), ID_A.into())])
            );

            let (_temp, _path, doc) =
                doc_with(&format!("[steam_ids]\nsekiro = \"{ID_B}\"\n\n{legacy}"));
            assert_eq!(
                doc.core().unwrap().steam_ids,
                BTreeMap::from([("sekiro".into(), ID_B.into())])
            );

            // An empty table still counts: nothing falls back.
            let (_temp, _path, doc) = doc_with(&format!("[steam_ids]\n\n{legacy}"));
            assert!(doc.core().unwrap().steam_ids.is_empty());
        }

        #[test]
        fn loading_settings_never_writes_the_file() {
            let temp = crate::test_support::temp_dir();
            let legacy = format!("[app]\nsounds = false\n[app.steam_ids]\nds3 = \"{ID_A}\"\n");
            let path = write_config(&temp, &legacy);
            let settings = resolve_settings(SettingsOverrides::default(), &env_in(&temp)).unwrap();
            assert_eq!(settings.steam_ids["ds3"], ID_A);
            assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
        }

        #[test]
        fn invalid_steam_ids_name_their_key() {
            for (text, key) in [
                ("[steam_ids]\nds3 = \"7656\"\n", "steam_ids.ds3: "),
                ("[steam_ids]\nds3 = 7656\n", "steam_ids.ds3: "),
                ("[app.steam_ids]\nds3 = \"x\"\n", "app.steam_ids.ds3: "),
                ("[app.steam_ids]\nds3 = 1\n", "app.steam_ids.ds3: "),
                ("[app]\nsteam_ids = 1\n", "app.steam_ids: "),
            ] {
                let (_temp, _path, doc) = doc_with(text);
                let err = format!("{:#}", doc.core().unwrap_err());
                assert!(err.contains(key), "{text}: {err}");
            }
        }

        #[test]
        fn set_core_moves_app_steam_ids_and_keeps_the_rest_of_app() {
            let (_temp, path, mut doc) = doc_with(&format!(
                "[app]\nsounds = false # quiet\n\n[app.steam_ids]\nds3 = \"{ID_A}\"\n"
            ));
            let core = doc.core().unwrap();
            doc.set_core(&core);
            doc.save().unwrap();

            let text = fs::read_to_string(&path).unwrap();
            assert!(!text.contains("app.steam_ids"), "{text}");
            assert!(text.contains("[app]\nsounds = false # quiet\n"), "{text}");
            assert!(
                text.contains(&format!("[steam_ids]\nds3 = \"{ID_A}\"\n")),
                "{text}"
            );
            assert_eq!(ConfigDocument::load(&path).unwrap().core().unwrap(), core);
        }

        #[test]
        fn set_core_edits_steam_ids_in_place() {
            let (_temp, path, mut doc) = doc_with(&format!(
                "[steam_ids]\n# mine\nds3 = \"{ID_A}\" # main\nsekiro = \"{ID_A}\"\n"
            ));
            let mut core = doc.core().unwrap();
            core.steam_ids.insert("ds3".into(), ID_B.into());
            core.steam_ids.remove("sekiro");
            core.steam_ids.insert("elden-ring".into(), ID_A.into());
            doc.set_core(&core);
            doc.save().unwrap();

            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                format!("[steam_ids]\n# mine\nds3 = \"{ID_B}\" # main\nelden-ring = \"{ID_A}\"\n")
            );
        }

        #[test]
        fn save_refuses_an_invalid_steam_id() {
            let (_temp, path, mut doc) = doc_with("");
            let mut core = doc.core().unwrap();
            core.steam_ids.insert("ds3".into(), "me".into());
            doc.set_core(&core);
            let err = format!("{:#}", doc.save().unwrap_err());
            assert!(err.contains("steam_ids.ds3"), "{err}");
            assert_eq!(fs::read_to_string(&path).unwrap(), "");
        }

        #[test]
        fn other_tables_survive_set_core_and_save() {
            let original = "[app]\nsounds = false # quiet\n[app.window]\nwidth = 800\n\n[backup]\ncompression = \"deflate\"\n";
            let (_temp, path, mut doc) = doc_with(original);
            let mut core = doc.core().unwrap();
            core.retention.auto = 4;
            doc.set_core(&core);
            doc.table_mut("app")["sounds"] = toml_edit::value(true);
            doc.save().unwrap();

            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("[app.window]\nwidth = 800\n"), "{text}");
            assert!(
                text.contains("[backup]\ncompression = \"deflate\"\n"),
                "{text}"
            );
            let doc = ConfigDocument::load(&path).unwrap();
            assert_eq!(doc.table("app").unwrap()["sounds"].as_bool(), Some(true));
            assert_eq!(doc.core().unwrap().retention.auto, 4);
        }

        #[test]
        fn table_mut_creates_missing_tables() {
            let (_temp, path, mut doc) = doc_with("");
            doc.table_mut("app")["sounds"] = toml_edit::value(false);
            doc.save().unwrap();
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "[app]\nsounds = false\n"
            );
        }
    }
}
