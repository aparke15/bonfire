//! The desktop app's own settings, kept in the `[app]` table of
//! `config.toml`. The file itself, and its core sections, belong to
//! [`savecore::config::ConfigDocument`]; this module only reads and writes
//! `[app]` through it. The Steam account per game is core config
//! (`[steam_ids]`), edited through [`CoreConfig`].

use crate::theme;
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use savecore::{
    config::{ConfigDocument, CoreConfig, set_value},
    toml_edit::{self, Item},
};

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
    /// `system`, or the id of a built-in theme. Kept as written when it's
    /// neither, such as one from a newer version.
    pub theme: String,
    /// Games whose saves are backed up automatically while the app runs.
    pub auto_backup: Vec<String>,
    /// The game hotkeys act on when no supported game is running.
    pub active_game: Option<String>,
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
            theme: theme::SYSTEM.into(),
            auto_backup: Vec::new(),
            active_game: None,
        }
    }
}

/// Reads `[app]` from the config document; missing or mistyped keys fall
/// back to their defaults.
pub fn app_settings(doc: &ConfigDocument) -> AppSettings {
    let defaults = AppSettings::default();
    let Some(app) = doc.table("app") else {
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
        theme: string_or("theme", &defaults.theme),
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
    }
}

/// Writes only the theme in `settings` into `[app]`.
pub fn set_theme(doc: &mut ConfigDocument, settings: &AppSettings) {
    set_value(doc.table_mut("app"), "theme", settings.theme.as_str());
}

/// Writes `settings` into `[app]`, after checking the hotkeys. Touches no
/// other table, and leaves an older `[app].steam_ids` for
/// [`ConfigDocument::set_core`] to move.
pub fn set_app_settings(doc: &mut ConfigDocument, settings: &AppSettings) -> anyhow::Result<()> {
    for key in [&settings.quicksave_key, &settings.quickload_key] {
        if key.parse::<global_hotkey::hotkey::HotKey>().is_err() {
            bail!(
                "'{key}' is not a valid key or key combination (examples: F5, Ctrl+F9, Alt+Shift+Q)"
            );
        }
    }
    if settings
        .quicksave_key
        .eq_ignore_ascii_case(&settings.quickload_key)
    {
        bail!("quicksave and quickload need different keys");
    }

    set_theme(doc, settings);
    let app = doc.table_mut("app");
    set_value(app, "hotkeys_enabled", settings.hotkeys_enabled);
    set_value(app, "quicksave_key", settings.quicksave_key.trim());
    set_value(app, "quickload_key", settings.quickload_key.trim());
    set_value(app, "notifications", settings.notifications);
    set_value(app, "sounds", settings.sounds);
    set_value(app, "close_to_tray", settings.close_to_tray);
    set_value(app, "start_minimized", settings.start_minimized);
    set_value(app, "start_on_login", settings.start_on_login);
    let mut games = toml_edit::Array::new();
    for game in &settings.auto_backup {
        games.push(game.as_str());
    }
    set_value(app, "auto_backup", games);
    match settings
        .active_game
        .as_deref()
        .map(str::trim)
        .filter(|game| !game.is_empty())
    {
        Some(game) => set_value(app, "active_game", game),
        None => {
            app.remove("active_game");
        }
    }
    Ok(())
}

/// Saves the Settings screen: the core sections when they could be read
/// (`core` is `None` while they can't), then `[app]`.
pub fn save_settings(
    doc: &mut ConfigDocument,
    core: Option<&CoreConfig>,
    settings: &AppSettings,
) -> anyhow::Result<()> {
    if let Some(core) = core {
        doc.set_core(core);
    }
    set_app_settings(doc, settings)?;
    doc.save()
}

/// Sets (or, with `None`, clears) the Steam account for `game` in
/// `[steam_ids]` and saves. Fails while the core sections can't be read.
pub fn set_steam_account(
    doc: &mut ConfigDocument,
    game: &str,
    steam_id64: Option<String>,
) -> anyhow::Result<()> {
    let mut core = doc.core()?;
    match steam_id64 {
        Some(id) => core.steam_ids.insert(game.to_string(), id),
        None => core.steam_ids.remove(game),
    };
    doc.set_core(&core);
    doc.save()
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
    match path.map(ConfigDocument::load) {
        Some(Ok(doc)) => (app_settings(&doc), None),
        Some(Err(error)) => (AppSettings::default(), Some(format!("{error:#}"))),
        None => (AppSettings::default(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        let doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(app_settings(&doc), AppSettings::default());
    }

    #[test]
    fn reads_app_section() {
        let (_dir, path) = temp_config(
            "[app]\nquicksave_key = \"Ctrl+F5\"\nnotifications = false\nauto_backup = [\"elden-ring\"]\nactive_game = \"ds3\"\n",
        );
        let settings = app_settings(&ConfigDocument::load(&path).unwrap());
        assert_eq!(settings.quicksave_key, "Ctrl+F5");
        assert_eq!(settings.quickload_key, DEFAULT_QUICKLOAD_KEY);
        assert!(!settings.notifications);
        assert_eq!(settings.auto_backup, ["elden-ring"]);
        assert_eq!(settings.active_game.as_deref(), Some("ds3"));
    }

    #[test]
    fn app_settings_round_trip_and_keep_comments() {
        let (_dir, path) = temp_config("# my settings\n[app]\nsounds = true # beep\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.sounds = false;
        settings.auto_backup = vec!["ds3".into()];
        settings.active_game = Some("ds3".into());
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my settings\n"), "{text}");
        assert!(text.contains("sounds = false # beep\n"), "{text}");
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()),
            settings
        );
    }

    #[test]
    fn theme_is_written_alone_and_unknown_ones_survive() {
        let (_dir, path) =
            temp_config("[app]\nquicksave_key = \"oops\"\ntheme = \"ember\" # cozy\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        assert_eq!(settings.theme, "ember");
        settings.theme = "from-the-future".into();
        set_theme(&mut doc, &settings);
        doc.save().unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "[app]\nquicksave_key = \"oops\"\ntheme = \"from-the-future\" # cozy\n"
        );

        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.quicksave_key = "F5".into();
        set_app_settings(&mut doc, &settings).unwrap();
        assert_eq!(app_settings(&doc).theme, "from-the-future");
    }

    #[test]
    fn clearing_active_game_removes_the_key() {
        let (_dir, path) = temp_config("[app]\nactive_game = \"ds3\"\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.active_game = None;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("active_game"));
    }

    #[test]
    fn app_only_change_leaves_invalid_retention_as_it_was() {
        let (_dir, path) = temp_config(
            "[paths]\nbackup_root = \"~/saves\" # mine\n\n[retention]\nquick = \"ten\" # typo\nauto = 5\n\n[app]\nsounds = true\n",
        );
        let mut doc = ConfigDocument::load(&path).unwrap();
        assert!(doc.core().is_err());
        let mut settings = app_settings(&doc);
        settings.sounds = false;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with(
                "[paths]\nbackup_root = \"~/saves\" # mine\n\n[retention]\nquick = \"ten\" # typo\nauto = 5\n\n[app]\n"
            ),
            "{text}"
        );
        assert!(text.contains("sounds = false"), "{text}");
        let err = format!(
            "{:#}",
            ConfigDocument::load(&path).unwrap().core().unwrap_err()
        );
        assert!(err.contains("retention.quick"), "{err}");
    }

    const ID_A: &str = "76561198000000000";
    const ID_B: &str = "76561198000000001";

    #[test]
    fn saving_settings_moves_app_steam_ids_into_core_config() {
        let (_dir, path) = temp_config(&format!(
            "# mine\n[app]\nsounds = true # beep\nactive_game = \"ds3\"\n\n[app.steam_ids]\nds3 = \"{ID_A}\"\n"
        ));
        let mut doc = ConfigDocument::load(&path).unwrap();
        let core = doc.core().unwrap();
        let mut settings = app_settings(&doc);
        settings.sounds = false;
        save_settings(&mut doc, Some(&core), &settings).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("app.steam_ids"), "{text}");
        assert!(
            text.contains(&format!("[steam_ids]\nds3 = \"{ID_A}\"\n")),
            "{text}"
        );
        assert!(
            text.contains("[app]\nsounds = false # beep\nactive_game = \"ds3\"\n"),
            "{text}"
        );
        let doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(doc.core().unwrap().steam_ids["ds3"], ID_A);
        assert_eq!(app_settings(&doc), settings);
    }

    #[test]
    fn app_only_changes_leave_app_steam_ids_for_the_core() {
        let original = format!("[app]\nsounds = true\n[app.steam_ids]\nds3 = \"{ID_A}\"\n");
        let (_dir, path) = temp_config(&original);
        let mut doc = ConfigDocument::load(&path).unwrap();
        let settings = app_settings(&doc);
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&format!("[app.steam_ids]\nds3 = \"{ID_A}\"\n")),
            "{text}"
        );
        assert!(!text.contains("\n[steam_ids]"), "{text}");
        let core = ConfigDocument::load(&path).unwrap().core().unwrap();
        assert_eq!(core.steam_ids["ds3"], ID_A);
    }

    #[test]
    fn steam_account_is_set_and_cleared_in_core_config() {
        let (_dir, path) = temp_config(&format!(
            "[app]\nsounds = true\n[app.steam_ids]\nds3 = \"{ID_A}\"\nsekiro = \"{ID_A}\"\n"
        ));
        let mut doc = ConfigDocument::load(&path).unwrap();
        set_steam_account(&mut doc, "ds3", Some(ID_B.into())).unwrap();
        set_steam_account(&mut doc, "sekiro", None).unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("[app]\nsounds = true\n\n[steam_ids]\nds3 = \"{ID_B}\"\n")
        );
    }

    #[test]
    fn rejects_bad_or_duplicate_hotkeys() {
        let (_dir, path) = temp_config("");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.quicksave_key = "Hyper+Banana".into();
        assert!(
            set_app_settings(&mut doc, &settings)
                .unwrap_err()
                .to_string()
                .contains("not a valid key")
        );
        settings.quicksave_key = "f9".into();
        assert!(
            set_app_settings(&mut doc, &settings)
                .unwrap_err()
                .to_string()
                .contains("different keys")
        );
    }
}
