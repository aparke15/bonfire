//! The desktop app's own settings, kept in the `[app]` section of the same
//! `config.toml` that `savecore` reads (the core ignores that section), and
//! the editor for the whole file.
//!
//! Edits go through `toml_edit`, so comments and formatting the user wrote
//! survive a save from the settings screen.

use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use savecore::config::Retention;
use std::{collections::BTreeMap, fs};
use toml_edit::{DocumentMut, Item, Table, value};

pub const DEFAULT_QUICKSAVE_KEY: &str = "F5";
pub const DEFAULT_QUICKLOAD_KEY: &str = "F9";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub hotkeys_enabled: bool,
    pub quicksave_key: String,
    pub quickload_key: String,
    /// Desktop notification after each quicksave / quickload.
    pub notifications: bool,
    /// A short sound after each quicksave / quickload, for feedback while a
    /// fullscreen game hides notifications.
    pub sounds: bool,
    /// Closing the window keeps the app running in the tray.
    pub close_to_tray: bool,
    pub start_minimized: bool,
    pub start_on_login: bool,
    /// Games whose saves are backed up automatically while the app runs.
    pub auto_backup: Vec<String>,
    /// The game hotkeys act on when no supported game is running.
    pub active_game: Option<String>,
    /// Steam account (SteamID64) to use per game, when a game has several.
    pub steam_ids: BTreeMap<String, String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hotkeys_enabled: true,
            quicksave_key: DEFAULT_QUICKSAVE_KEY.into(),
            quickload_key: DEFAULT_QUICKLOAD_KEY.into(),
            notifications: true,
            sounds: true,
            close_to_tray: true,
            start_minimized: false,
            start_on_login: false,
            auto_backup: Vec::new(),
            active_game: None,
            steam_ids: BTreeMap::new(),
        }
    }
}

/// The editable parts of `config.toml`, as written (unresolved).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditableConfig {
    pub backup_root: String,
    pub steam_root_override: String,
    pub retention: Retention,
    pub app: AppSettings,
}

/// A parsed `config.toml` that can be edited and written back.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    pub path: Utf8PathBuf,
    doc: DocumentMut,
}

impl ConfigFile {
    /// Reads `path`; a missing file is an empty config.
    pub fn load(path: &Utf8Path) -> anyhow::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error).with_context(|| format!("failed to read {path}")),
        };
        let doc = text
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse {path}"))?;
        Ok(Self {
            path: path.to_path_buf(),
            doc,
        })
    }

    pub fn app_settings(&self) -> AppSettings {
        let defaults = AppSettings::default();
        let Some(app) = self.doc.get("app").and_then(Item::as_table_like) else {
            return defaults;
        };
        let bool_or =
            |key: &str, default: bool| app.get(key).and_then(Item::as_bool).unwrap_or(default);
        let string_or = |key: &str, default: &str| {
            app.get(key)
                .and_then(Item::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| default.to_string())
        };
        AppSettings {
            hotkeys_enabled: bool_or("hotkeys_enabled", defaults.hotkeys_enabled),
            quicksave_key: string_or("quicksave_key", &defaults.quicksave_key),
            quickload_key: string_or("quickload_key", &defaults.quickload_key),
            notifications: bool_or("notifications", defaults.notifications),
            sounds: bool_or("sounds", defaults.sounds),
            close_to_tray: bool_or("close_to_tray", defaults.close_to_tray),
            start_minimized: bool_or("start_minimized", defaults.start_minimized),
            start_on_login: bool_or("start_on_login", defaults.start_on_login),
            auto_backup: app
                .get("auto_backup")
                .and_then(Item::as_array)
                .map(|games| {
                    games
                        .iter()
                        .filter_map(|game| game.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            active_game: app
                .get("active_game")
                .and_then(Item::as_str)
                .filter(|game| !game.is_empty())
                .map(str::to_string),
            steam_ids: app
                .get("steam_ids")
                .and_then(Item::as_table_like)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|(game, id)| Some((game.to_string(), id.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn editable(&self) -> EditableConfig {
        let paths = self.doc.get("paths").and_then(Item::as_table_like);
        let path_value = |key: &str| {
            paths
                .and_then(|paths| paths.get(key))
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let retention = self.doc.get("retention").and_then(Item::as_table_like);
        let defaults = Retention::default();
        let count = |key: &str, default: u32| {
            retention
                .and_then(|table| table.get(key))
                .and_then(Item::as_integer)
                .and_then(|count| u32::try_from(count).ok())
                .unwrap_or(default)
        };
        EditableConfig {
            backup_root: path_value("backup_root"),
            steam_root_override: path_value("steam_root_override"),
            retention: Retention {
                quick: count("quick", defaults.quick),
                auto: count("auto", defaults.auto),
                safety: count("safety", defaults.safety),
                trash_days: count("trash_days", defaults.trash_days),
            },
            app: self.app_settings(),
        }
    }

    /// Applies `config` to the document. Empty path strings remove the key,
    /// so the core falls back to its defaults.
    pub fn apply(&mut self, config: &EditableConfig) -> anyhow::Result<()> {
        for key in [&config.app.quicksave_key, &config.app.quickload_key] {
            if key.parse::<global_hotkey::hotkey::HotKey>().is_err() {
                bail!(
                    "'{key}' is not a valid key or key combination (examples: F5, Ctrl+F9, Alt+Shift+Q)"
                );
            }
        }
        if config
            .app
            .quicksave_key
            .eq_ignore_ascii_case(&config.app.quickload_key)
        {
            bail!("quicksave and quickload need different keys");
        }

        let paths = table(&mut self.doc, "paths");
        set_or_remove(paths, "backup_root", &config.backup_root);
        set_or_remove(paths, "steam_root_override", &config.steam_root_override);

        let retention = table(&mut self.doc, "retention");
        set(retention, "quick", i64::from(config.retention.quick));
        set(retention, "auto", i64::from(config.retention.auto));
        set(retention, "safety", i64::from(config.retention.safety));
        set(
            retention,
            "trash_days",
            i64::from(config.retention.trash_days),
        );

        let app = table(&mut self.doc, "app");
        let settings = &config.app;
        set(app, "hotkeys_enabled", settings.hotkeys_enabled);
        set(app, "quicksave_key", settings.quicksave_key.trim());
        set(app, "quickload_key", settings.quickload_key.trim());
        set(app, "notifications", settings.notifications);
        set(app, "sounds", settings.sounds);
        set(app, "close_to_tray", settings.close_to_tray);
        set(app, "start_minimized", settings.start_minimized);
        set(app, "start_on_login", settings.start_on_login);
        let mut games = toml_edit::Array::new();
        for game in &settings.auto_backup {
            games.push(game.as_str());
        }
        set(app, "auto_backup", games);
        set_or_remove(
            app,
            "active_game",
            settings.active_game.as_deref().unwrap_or(""),
        );
        let mut ids = Table::new();
        for (game, id) in &settings.steam_ids {
            ids[game.as_str()] = value(id.as_str());
        }
        app["steam_ids"] = Item::Table(ids);
        Ok(())
    }

    pub fn save(&self) -> anyhow::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("failed to create {parent}"))?;
        }
        let partial = self.path.with_extension("toml.partial");
        fs::write(&partial, self.doc.to_string())
            .with_context(|| format!("failed to write {partial}"))?;
        fs::rename(&partial, &self.path)
            .with_context(|| format!("failed to move {partial} into place"))
    }
}

fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> &'a mut Table {
    if !doc.get(name).is_some_and(Item::is_table) {
        doc[name] = Item::Table(Table::new());
    }
    doc[name].as_table_mut().expect("just made it a table")
}

fn set_or_remove(table: &mut Table, key: &str, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        table.remove(key);
    } else {
        set(table, key, text);
    }
}

/// Sets `key`, keeping the comments and spacing around an existing value
/// and leaving it untouched when it doesn't change.
fn set(table: &mut Table, key: &str, new: impl Into<toml_edit::Value>) {
    let mut new = new.into();
    if let Some(existing) = table.get_mut(key).and_then(Item::as_value_mut) {
        if existing.to_string().trim() == new.to_string().trim() {
            return;
        }
        *new.decor_mut() = existing.decor().clone();
        *existing = new;
        return;
    }
    table[key] = value(new);
}

/// The settings file the app edits: the one the core loaded, or the default
/// location when none exists yet.
pub fn config_path(settings: &savecore::Settings) -> anyhow::Result<Utf8PathBuf> {
    settings
        .config_path
        .clone()
        .context("no config file location is available on this system")
}

/// Loads the app settings, falling back to defaults when the file is missing
/// or unreadable (the error is returned alongside for display).
pub fn load_app_settings(path: Option<&Utf8Path>) -> (AppSettings, Option<String>) {
    match path.map(ConfigFile::load) {
        Some(Ok(file)) => (file.app_settings(), None),
        Some(Err(error)) => (AppSettings::default(), Some(format!("{error:#}"))),
        None => (AppSettings::default(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(contents: &str) -> (tempfile::TempDir, Utf8PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(dir.path().join("config.toml")).unwrap();
        if !contents.is_empty() {
            fs::write(&path, contents).unwrap();
        }
        (dir, path)
    }

    #[test]
    fn missing_file_gives_defaults() {
        let (_dir, path) = temp_config("");
        let file = ConfigFile::load(&path).unwrap();
        assert_eq!(file.app_settings(), AppSettings::default());
        assert_eq!(file.editable().retention, Retention::default());
    }

    #[test]
    fn reads_app_section() {
        let (_dir, path) = temp_config(
            "[app]\nquicksave_key = \"Ctrl+F5\"\nnotifications = false\nauto_backup = [\"elden-ring\"]\nactive_game = \"ds3\"\n[app.steam_ids]\nds3 = \"76561198000000000\"\n",
        );
        let settings = ConfigFile::load(&path).unwrap().app_settings();
        assert_eq!(settings.quicksave_key, "Ctrl+F5");
        assert_eq!(settings.quickload_key, DEFAULT_QUICKLOAD_KEY);
        assert!(!settings.notifications);
        assert_eq!(settings.auto_backup, ["elden-ring"]);
        assert_eq!(settings.active_game.as_deref(), Some("ds3"));
        assert_eq!(settings.steam_ids["ds3"], "76561198000000000");
    }

    #[test]
    fn save_round_trips_and_keeps_comments() {
        let (_dir, path) = temp_config(
            "# my settings\n[paths]\nbackup_root = \"~/saves\" # keep this\nmanifests = \"games.json\"\n",
        );
        let mut file = ConfigFile::load(&path).unwrap();
        let mut config = file.editable();
        assert_eq!(config.backup_root, "~/saves");
        config.steam_root_override = "/mnt/steam".into();
        config.retention.quick = 3;
        config.app.auto_backup = vec!["ds3".into()];
        config
            .app
            .steam_ids
            .insert("ds3".into(), "76561198000000000".into());
        file.apply(&config).unwrap();
        file.save().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my settings"));
        assert!(text.contains("# keep this"));
        assert!(text.contains("manifests = \"games.json\""));
        let reloaded = ConfigFile::load(&path).unwrap().editable();
        assert_eq!(reloaded, config);

        // The core still accepts the file.
        fs::write(path.with_file_name("games.json"), "[]").unwrap();
        let env = savecore::Environment {
            config_dir: Some(path.parent().unwrap().to_path_buf()),
            data_dir: Some(path.parent().unwrap().join("data")),
            steam_root: None,
            current_dir: None,
            ..Default::default()
        };
        let settings =
            savecore::config::resolve_settings(savecore::SettingsOverrides::default(), &env)
                .unwrap();
        assert_eq!(settings.retention.quick, 3);
    }

    #[test]
    fn empty_paths_remove_the_key() {
        let (_dir, path) = temp_config("[paths]\nbackup_root = \"/x\"\n");
        let mut file = ConfigFile::load(&path).unwrap();
        let mut config = file.editable();
        config.backup_root.clear();
        file.apply(&config).unwrap();
        assert!(!file.doc.to_string().contains("backup_root"));
    }

    #[test]
    fn rejects_bad_or_duplicate_hotkeys() {
        let (_dir, path) = temp_config("");
        let mut file = ConfigFile::load(&path).unwrap();
        let mut config = file.editable();
        config.app.quicksave_key = "Hyper+Banana".into();
        assert!(
            file.apply(&config)
                .unwrap_err()
                .to_string()
                .contains("not a valid key")
        );
        config.app.quicksave_key = "f9".into();
        assert!(
            file.apply(&config)
                .unwrap_err()
                .to_string()
                .contains("different keys")
        );
    }
}
