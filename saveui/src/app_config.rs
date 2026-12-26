//! The desktop app's own settings, kept in the `[app]` table of
//! `config.toml`. The file itself, and its core sections, belong to
//! [`savecore::config::ConfigDocument`]; this module only reads and writes
//! `[app]` through it. The Steam account per game is core config
//! (`[steam_ids]`), edited through [`CoreConfig`].

use crate::theme::{self, CustomTheme, ThemeColors};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use savecore::{
    config::{ConfigDocument, CoreConfig, set_value},
    snapshot::SnapshotKind,
    toml_edit::{self, Item, TableLike},
    types::SnapshotSummary,
};
use std::collections::BTreeMap;

pub const DEFAULT_QUICKSAVE_KEY: &str = "F5";
pub const DEFAULT_QUICKLOAD_KEY: &str = "F9";

/// Which snapshot kinds the browser shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindFilter {
    pub manual: bool,
    pub quick: bool,
    pub auto: bool,
    pub safety: bool,
}

impl Default for KindFilter {
    fn default() -> Self {
        Self {
            manual: true,
            quick: true,
            auto: true,
            safety: false,
        }
    }
}

impl KindFilter {
    pub const ALL: Self = Self {
        manual: true,
        quick: true,
        auto: true,
        safety: true,
    };

    pub fn shows(&self, snapshot: &SnapshotSummary) -> bool {
        match snapshot.kind {
            Some(SnapshotKind::Manual) => self.manual,
            Some(SnapshotKind::Quick) => self.quick,
            Some(SnapshotKind::Auto) => self.auto,
            Some(SnapshotKind::Safety) => self.safety,
            // Incomplete or unreadable snapshots always show, with a warning.
            None => true,
        }
    }

    /// Enables the kind of `snapshot` if the filter currently hides it.
    pub fn ensure_shows(&mut self, snapshot: &SnapshotSummary) {
        match snapshot.kind {
            Some(SnapshotKind::Manual) => self.manual = true,
            Some(SnapshotKind::Quick) => self.quick = true,
            Some(SnapshotKind::Auto) => self.auto = true,
            Some(SnapshotKind::Safety) => self.safety = true,
            None => {}
        }
    }

    /// How the toolbar's Kinds popover button names the current selection.
    pub fn button_label(&self) -> &'static str {
        match usize::from(self.manual)
            + usize::from(self.quick)
            + usize::from(self.auto)
            + usize::from(self.safety)
        {
            4 => "All kinds",
            3 => "3 of 4 kinds",
            2 => "2 of 4 kinds",
            1 => "1 of 4 kinds",
            _ => "0 of 4 kinds",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub hotkeys_enabled: bool,
    pub quicksave_key: String,
    pub quickload_key: String,
    /// The instant quitout key; empty leaves it unbound (the default).
    pub quitout_key: String,
    /// Quickload quits the game to the title screen first (instant
    /// quitout) when a character is loaded.
    pub quickload_quits_out: bool,
    /// Desktop notification after each quicksave / quickload.
    pub notifications: bool,
    /// A short sound after each quicksave / quickload, for feedback while a
    /// fullscreen game hides notifications.
    pub sounds: bool,
    /// Closing the window keeps the app running in the tray.
    pub close_to_tray: bool,
    pub start_minimized: bool,
    pub start_on_login: bool,
    /// `system`, the id of a built-in theme, or the name of one in `themes`.
    /// Kept as written when it's none of them, such as one from a newer
    /// version.
    pub theme: String,
    /// The player's own themes, by name. Read here, but changed only through
    /// [`save_custom_theme`] and [`delete_custom_theme`].
    pub themes: Vec<CustomTheme>,
    /// Games whose saves are backed up automatically while the app runs.
    pub auto_backup: Vec<String>,
    /// The game hotkeys act on when no supported game is running.
    pub active_game: Option<String>,
    /// Whether the player dismissed the checkpoint card's running-game
    /// quickload hint.
    pub quickload_hint_dismissed: bool,
    /// Show the game's locally cached Steam hero art behind the checkpoint
    /// card.
    pub show_game_art: bool,
    /// Show the attempt count ("attempt n") on the checkpoint card.
    pub show_attempt_count: bool,
    /// Per-game snapshot table sort order in `[app.snapshot_sort]`, e.g.
    /// `elden-ring = "label.asc"`. Read here, but changed only through
    /// [`set_snapshot_sort`], outside the Settings draft.
    pub snapshot_sort: BTreeMap<String, String>,
    /// Which snapshot kinds the browser shows (`[app].snapshot_kinds`). Read
    /// here, but changed only through [`set_snapshot_kinds`], outside the
    /// Settings draft.
    pub snapshot_kinds: KindFilter,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hotkeys_enabled: true,
            quicksave_key: DEFAULT_QUICKSAVE_KEY.into(),
            quickload_key: DEFAULT_QUICKLOAD_KEY.into(),
            quitout_key: String::new(),
            quickload_quits_out: false,
            notifications: true,
            sounds: true,
            close_to_tray: true,
            start_minimized: false,
            start_on_login: false,
            theme: theme::SYSTEM.into(),
            themes: Vec::new(),
            auto_backup: Vec::new(),
            active_game: None,
            quickload_hint_dismissed: false,
            show_game_art: true,
            show_attempt_count: true,
            snapshot_sort: BTreeMap::new(),
            snapshot_kinds: KindFilter::default(),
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
        quitout_key: string_or("quitout_key", &defaults.quitout_key),
        quickload_quits_out: bool_or("quickload_quits_out", defaults.quickload_quits_out),
        notifications: bool_or("notifications", defaults.notifications),
        sounds: bool_or("sounds", defaults.sounds),
        close_to_tray: bool_or("close_to_tray", defaults.close_to_tray),
        start_minimized: bool_or("start_minimized", defaults.start_minimized),
        start_on_login: bool_or("start_on_login", defaults.start_on_login),
        theme: string_or("theme", &defaults.theme),
        themes: custom_themes(doc).0,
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
        quickload_hint_dismissed: bool_or(
            "quickload_hint_dismissed",
            defaults.quickload_hint_dismissed,
        ),
        show_game_art: bool_or("show_game_art", defaults.show_game_art),
        show_attempt_count: bool_or("show_attempt_count", defaults.show_attempt_count),
        snapshot_sort: app
            .get("snapshot_sort")
            .and_then(Item::as_table_like)
            .map(|table| {
                table
                    .iter()
                    .filter_map(|(game, item)| {
                        item.as_str()
                            .map(|sort| (game.to_string(), sort.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        snapshot_kinds: app
            .get("snapshot_kinds")
            .and_then(Item::as_array)
            .map(|kinds| {
                let mut filter = KindFilter {
                    manual: false,
                    quick: false,
                    auto: false,
                    safety: false,
                };
                for kind in kinds.iter().filter_map(toml_edit::Value::as_str) {
                    if kind.eq_ignore_ascii_case("manual") {
                        filter.manual = true;
                    } else if kind.eq_ignore_ascii_case("quick") {
                        filter.quick = true;
                    } else if kind.eq_ignore_ascii_case("auto") {
                        filter.auto = true;
                    } else if kind.eq_ignore_ascii_case("safety") {
                        filter.safety = true;
                    }
                }
                filter
            })
            .unwrap_or_default(),
    }
}

/// The player's themes in `[app.themes]`, and what's wrong with those that
/// can't be used. Nothing is done to the latter in the file.
pub fn custom_themes(doc: &ConfigDocument) -> (Vec<CustomTheme>, Vec<String>) {
    let mut themes = Vec::new();
    let mut problems = Vec::new();
    if let Some(table) = themes_table(doc) {
        for (name, item) in table.iter() {
            match theme_colors(item) {
                Ok(colors) => themes.push(CustomTheme {
                    name: name.to_string(),
                    colors,
                }),
                Err(problem) => problems.push(format!("Theme \"{name}\" can't be used. {problem}")),
            }
        }
    }
    (themes, problems)
}

fn themes_table(doc: &ConfigDocument) -> Option<&dyn TableLike> {
    doc.table("app")?.get("themes")?.as_table_like()
}

fn theme_colors(item: &Item) -> Result<ThemeColors, String> {
    let color = |key: &str| {
        let value = item.get(key).ok_or(format!("It has no `{key}` color."))?;
        value
            .as_str()
            .and_then(theme::parse_hex)
            .ok_or(format!("Its `{key}` isn't a color like \"#1a2b3c\"."))
    };
    let colors = ThemeColors {
        background: color("background")?,
        text: color("text")?,
        accent: color("accent")?,
    };
    match colors.problems() {
        problems if problems.is_empty() => Ok(colors),
        problems => Err(problems.join(" ")),
    }
}

/// Switches to the theme `id`.
pub fn set_theme(doc: &mut ConfigDocument, id: &str) {
    set_value(doc.table_mut("app"), "theme", id);
}

/// Saves `game`'s snapshot table sort order in `[app.snapshot_sort]`, without
/// touching other games or the Settings draft.
pub fn set_snapshot_sort(doc: &mut ConfigDocument, game: &str, sort: &str) -> anyhow::Result<()> {
    let app = doc.table_mut("app");
    let table = app
        .entry("snapshot_sort")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("`app.snapshot_sort` in the settings file isn't a table")?;
    set_value(table, game, sort);
    Ok(())
}

/// Saves the snapshot kind filter in `[app].snapshot_kinds`, without touching
/// the Settings draft.
pub fn set_snapshot_kinds(doc: &mut ConfigDocument, kinds: KindFilter) {
    let mut array = toml_edit::Array::new();
    for (enabled, name) in [
        (kinds.manual, "manual"),
        (kinds.quick, "quick"),
        (kinds.auto, "auto"),
        (kinds.safety, "safety"),
    ] {
        if enabled {
            array.push(name);
        }
    }
    set_value(doc.table_mut("app"), "snapshot_kinds", array);
}

/// Adds the player's theme, or replaces the one called `original`, and
/// switches to it.
pub fn save_custom_theme(
    doc: &mut ConfigDocument,
    original: Option<&str>,
    theme: &CustomTheme,
) -> anyhow::Result<()> {
    let name = theme.name.trim();
    // A theme may keep a name that a newer version made a built-in one's.
    if original != Some(name)
        && let Some(problem) = theme::name_problem(name)
    {
        bail!(problem);
    }
    if let Some(problem) = theme.colors.problems().first() {
        bail!(problem.clone());
    }
    // Also the ones that can't be used: they're still in the file.
    let taken = themes_table(doc).is_some_and(|table| {
        table.iter().any(|(other, _)| {
            original != Some(other) && other.to_lowercase() == name.to_lowercase()
        })
    });
    if taken {
        bail!("There is already a theme called \"{name}\".");
    }

    let app = doc.table_mut("app");
    let themes = app
        .entry("themes")
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            // No empty `[app.themes]` header.
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .context("`app.themes` in the settings file isn't a table")?;
    if let Some(original) = original.filter(|original| *original != name) {
        themes.remove(original);
    }
    if themes.get(name).is_none() {
        themes.insert(name, toml_edit::table());
    }
    let entry = themes
        .get_mut(name)
        .and_then(Item::as_table_like_mut)
        .context("the theme in the settings file isn't a table")?;
    for (key, color) in [
        ("background", theme.colors.background),
        ("text", theme.colors.text),
        ("accent", theme.colors.accent),
    ] {
        set_value(entry, key, theme::to_hex(color));
    }
    set_theme(doc, name);
    Ok(())
}

/// Removes the player's theme, and switches to System if it was in use.
pub fn delete_custom_theme(doc: &mut ConfigDocument, name: &str) {
    let app = doc.table_mut("app");
    if let Some(themes) = app.get_mut("themes").and_then(Item::as_table_like_mut) {
        themes.remove(name);
        if themes.is_empty() {
            app.remove("themes");
        }
    }
    if app.get("theme").and_then(Item::as_str) == Some(name) {
        set_theme(doc, theme::SYSTEM);
    }
}

/// Writes `settings` into `[app]`, after checking the hotkeys. Touches no
/// other table, leaves the player's themes alone, and leaves an older `[app].steam_ids` for
/// [`ConfigDocument::set_core`] to move.
pub fn set_app_settings(doc: &mut ConfigDocument, settings: &AppSettings) -> anyhow::Result<()> {
    let parse_hotkey = |key: &str| {
        key.parse::<global_hotkey::hotkey::HotKey>().map_err(|_| {
            anyhow::anyhow!(
                "'{key}' is not a valid key or key combination (examples: F5, Ctrl+F9, Alt+Shift+Q)"
            )
        })
    };
    let quicksave = parse_hotkey(&settings.quicksave_key)?;
    let quickload = parse_hotkey(&settings.quickload_key)?;
    if quicksave == quickload {
        bail!("quicksave and quickload need different keys");
    }
    let quitout = settings.quitout_key.trim();
    if !quitout.is_empty() {
        let quitout = parse_hotkey(quitout)?;
        if quitout == quicksave || quitout == quickload {
            bail!("quitout needs a key of its own, not the quicksave or quickload one");
        }
    }

    set_theme(doc, &settings.theme);
    let app = doc.table_mut("app");
    set_value(app, "hotkeys_enabled", settings.hotkeys_enabled);
    set_value(app, "quicksave_key", settings.quicksave_key.trim());
    set_value(app, "quickload_key", settings.quickload_key.trim());
    set_value(app, "quitout_key", settings.quitout_key.trim());
    set_value(app, "quickload_quits_out", settings.quickload_quits_out);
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
    set_value(
        app,
        "quickload_hint_dismissed",
        settings.quickload_hint_dismissed,
    );
    set_value(app, "show_game_art", settings.show_game_art);
    set_value(app, "show_attempt_count", settings.show_attempt_count);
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
        doc.set_core(core)?;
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
    doc.set_core(&core)?;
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
    fn quitout_key_is_optional_but_its_own() {
        let (_dir, path) = temp_config("");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        assert_eq!(settings.quitout_key, "");
        assert!(!settings.quickload_quits_out);

        // Unbound is fine and stays unbound.
        set_app_settings(&mut doc, &settings).unwrap();
        assert_eq!(app_settings(&doc).quitout_key, "");

        settings.quitout_key = " Ctrl+F8 ".into();
        settings.quickload_quits_out = true;
        set_app_settings(&mut doc, &settings).unwrap();
        let read = app_settings(&doc);
        assert_eq!(read.quitout_key, "Ctrl+F8");
        assert!(read.quickload_quits_out);

        settings.quitout_key = "F9".into();
        let error = set_app_settings(&mut doc, &settings).unwrap_err();
        assert!(error.to_string().contains("quitout needs a key of its own"));
        settings.quitout_key = "Ctrl+Nope".into();
        assert!(set_app_settings(&mut doc, &settings).is_err());
    }

    #[test]
    fn theme_is_written_alone_and_unknown_ones_survive() {
        let (_dir, path) =
            temp_config("[app]\nquicksave_key = \"oops\"\ntheme = \"ember\" # cozy\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(app_settings(&doc).theme, "ember");
        set_theme(&mut doc, "from-the-future");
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

    fn custom(name: &str, background: &str) -> CustomTheme {
        CustomTheme {
            name: name.into(),
            colors: ThemeColors {
                background: theme::parse_hex(background).unwrap(),
                text: theme::parse_hex("#f5e6e0").unwrap(),
                accent: theme::parse_hex("#e5484d").unwrap(),
            },
        }
    }

    #[test]
    fn custom_themes_are_added_edited_renamed_and_deleted() {
        let (_dir, path) = temp_config("# mine\n[app]\nsounds = true # beep\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let moon = custom("Blood moon", "#1a0808");
        save_custom_theme(&mut doc, None, &moon).unwrap();
        doc.save().unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# mine\n[app]\nsounds = true # beep\ntheme = \"Blood moon\"\n\n\
             [app.themes.\"Blood moon\"]\nbackground = \"#1a0808\"\ntext = \"#f5e6e0\"\naccent = \"#e5484d\"\n"
        );

        let mut doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(app_settings(&doc).themes, std::slice::from_ref(&moon));
        let other = custom("Other", "#000000");
        save_custom_theme(&mut doc, None, &other).unwrap();
        let eclipse = custom(" Eclipse ", "#100404");
        save_custom_theme(&mut doc, Some("Blood moon"), &eclipse).unwrap();
        let settings = app_settings(&doc);
        assert_eq!(settings.theme, "Eclipse");
        assert_eq!(settings.themes, [other, custom("Eclipse", "#100404")]);

        // Another setting doesn't touch them.
        set_app_settings(&mut doc, &settings).unwrap();
        assert_eq!(app_settings(&doc), settings);

        delete_custom_theme(&mut doc, "Other");
        assert_eq!(app_settings(&doc).theme, "Eclipse");
        delete_custom_theme(&mut doc, "Eclipse");
        assert_eq!(app_settings(&doc).theme, theme::SYSTEM);
        assert!(doc.table("app").unwrap().get("themes").is_none());
    }

    #[test]
    fn custom_themes_can_be_inline() {
        let (_dir, path) = temp_config(
            "[app]\nthemes = { a = { background = \"#1a0808\", text = \"#f5e6e0\", accent = \"#e5484d\" } }\n",
        );
        let mut doc = ConfigDocument::load(&path).unwrap();
        save_custom_theme(&mut doc, None, &custom("b", "#000000")).unwrap();
        doc.save().unwrap();
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).themes,
            [custom("a", "#1a0808"), custom("b", "#000000")]
        );
    }

    #[test]
    fn unusable_themes_are_explained_and_kept() {
        let broken = "[app.themes.faint]\nbackground = \"#777777\"\ntext = \"#888888\"\naccent = \"#ffffff\"\n\n\
                      [app.themes.half]\nbackground = \"#000000\"\n\n\
                      [app.themes.red]\nbackground = \"#000000\"\ntext = \"red\"\naccent = \"#ffffff\"\n";
        let (_dir, path) = temp_config(broken);
        let mut doc = ConfigDocument::load(&path).unwrap();
        let (themes, problems) = custom_themes(&doc);
        assert!(themes.is_empty());
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("faint") && problems[0].contains("hard to read"));
        assert!(problems[1].contains("no `text`"), "{problems:?}");
        assert!(problems[2].contains("`text` isn't a color"), "{problems:?}");

        save_custom_theme(&mut doc, None, &custom("fine", "#000000")).unwrap();
        delete_custom_theme(&mut doc, "fine");
        let settings = app_settings(&doc);
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(broken));
    }

    #[test]
    fn bad_custom_themes_are_refused_and_change_nothing() {
        let (_dir, path) = temp_config("[app.themes.Half]\nbackground = \"#000000\"\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        save_custom_theme(&mut doc, None, &custom("Mine", "#000000")).unwrap();
        let before = app_settings(&doc);
        let mut faint = custom("New", "#000000");
        faint.colors.text = theme::parse_hex("#333333").unwrap();
        for (theme, why) in [
            (custom("", "#000000"), "name"),
            (custom("navy", "#000000"), "built-in"),
            (custom("mine", "#000000"), "already"),
            (custom("half", "#000000"), "already"),
            (faint, "hard to read"),
        ] {
            let error = save_custom_theme(&mut doc, None, &theme).unwrap_err();
            assert!(error.to_string().contains(why), "{error}");
        }
        assert_eq!(app_settings(&doc), before);
        // Only its own name's capitals change.
        save_custom_theme(&mut doc, Some("Mine"), &custom("MINE", "#000000")).unwrap();
        assert_eq!(app_settings(&doc).themes, [custom("MINE", "#000000")]);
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

    #[test]
    fn quickload_hint_dismissed_round_trips() {
        let (_dir, path) = temp_config("");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        assert!(!settings.quickload_hint_dismissed);

        settings.quickload_hint_dismissed = true;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let reloaded = app_settings(&ConfigDocument::load(&path).unwrap());
        assert!(reloaded.quickload_hint_dismissed);
    }

    #[test]
    fn show_game_art_defaults_on_and_round_trips() {
        let (_dir, path) = temp_config("");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        assert!(settings.show_game_art);

        settings.show_game_art = false;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let reloaded = app_settings(&ConfigDocument::load(&path).unwrap());
        assert!(!reloaded.show_game_art);
    }

    #[test]
    fn show_attempt_count_defaults_on_and_round_trips() {
        let (_dir, path) = temp_config("");
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        assert!(settings.show_attempt_count);

        settings.show_attempt_count = false;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();

        let reloaded = app_settings(&ConfigDocument::load(&path).unwrap());
        assert!(!reloaded.show_attempt_count);
    }

    #[test]
    fn snapshot_sort_is_saved_per_game_outside_settings_draft() {
        let (_dir, path) = temp_config(
            "[app]\nquicksave_key = \"oops\"\nsounds = true # beep\n\n\
             [app.snapshot_sort]\nelden-ring = \"label.asc\" # bosses\n",
        );
        let mut doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(
            app_settings(&doc)
                .snapshot_sort
                .get("elden-ring")
                .map(String::as_str),
            Some("label.asc")
        );

        // Changing one game's sort writes alone (even with invalid hotkeys) and
        // preserves other games and comments.
        set_snapshot_sort(&mut doc, "ds3", "size.desc").unwrap();
        doc.save().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("elden-ring = \"label.asc\" # bosses\n"),
            "{text}"
        );
        assert!(text.contains("ds3 = \"size.desc\"\n"), "{text}");

        // Saving regular app settings leaves `[app.snapshot_sort]` untouched.
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.quicksave_key = "F5".into();
        settings.snapshot_sort.clear();
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();
        let reloaded = app_settings(&ConfigDocument::load(&path).unwrap());
        assert_eq!(
            reloaded.snapshot_sort.get("elden-ring").map(String::as_str),
            Some("label.asc")
        );
        assert_eq!(
            reloaded.snapshot_sort.get("ds3").map(String::as_str),
            Some("size.desc")
        );
    }

    #[test]
    fn snapshot_sort_can_be_inline_and_mistyped_falls_back() {
        let (_dir, path) = temp_config("[app]\nsnapshot_sort = { ds3 = \"kind.asc\" }\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(
            app_settings(&doc)
                .snapshot_sort
                .get("ds3")
                .map(String::as_str),
            Some("kind.asc")
        );
        set_snapshot_sort(&mut doc, "sekiro", "label.desc").unwrap();
        doc.save().unwrap();
        let reloaded = app_settings(&ConfigDocument::load(&path).unwrap());
        assert_eq!(
            reloaded.snapshot_sort.get("ds3").map(String::as_str),
            Some("kind.asc")
        );
        assert_eq!(
            reloaded.snapshot_sort.get("sekiro").map(String::as_str),
            Some("label.desc")
        );

        let (_dir, path) = temp_config("[app]\nsnapshot_sort = 42\n");
        let doc = ConfigDocument::load(&path).unwrap();
        assert!(app_settings(&doc).snapshot_sort.is_empty());
    }

    #[test]
    fn snapshot_kinds_round_trip_and_older_configs_keep_defaults() {
        // Older config without `snapshot_kinds` loads default (safety off).
        let (_dir, path) = temp_config("[app]\nquicksave_key = \"oops\"\nsounds = true\n");
        let mut doc = ConfigDocument::load(&path).unwrap();
        assert_eq!(app_settings(&doc).snapshot_kinds, KindFilter::default());

        // Written alone, even with invalid hotkeys.
        let all = KindFilter {
            manual: true,
            quick: true,
            auto: true,
            safety: true,
        };
        set_snapshot_kinds(&mut doc, all);
        doc.save().unwrap();
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).snapshot_kinds,
            all
        );

        // Empty selection is distinct from missing key.
        let none = KindFilter {
            manual: false,
            quick: false,
            auto: false,
            safety: false,
        };
        set_snapshot_kinds(&mut doc, none);
        doc.save().unwrap();
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).snapshot_kinds,
            none
        );

        // Saving regular app settings leaves `snapshot_kinds` untouched.
        let mut doc = ConfigDocument::load(&path).unwrap();
        let mut settings = app_settings(&doc);
        settings.quicksave_key = "F5".into();
        settings.snapshot_kinds = all;
        set_app_settings(&mut doc, &settings).unwrap();
        doc.save().unwrap();
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).snapshot_kinds,
            none
        );

        // Unknown values in array are ignored; mistyped value falls back to default.
        let (_dir, path) =
            temp_config("[app]\nsnapshot_kinds = [\"manual\", \"future-kind\", \"Safety\"]\n");
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).snapshot_kinds,
            KindFilter {
                manual: true,
                quick: false,
                auto: false,
                safety: true,
            }
        );
        let (_dir, path) = temp_config("[app]\nsnapshot_kinds = \"manual\"\n");
        assert_eq!(
            app_settings(&ConfigDocument::load(&path).unwrap()).snapshot_kinds,
            KindFilter::default()
        );
    }

    #[test]
    fn kind_filter_button_label_names_selection() {
        assert_eq!(KindFilter::default().button_label(), "3 of 4 kinds");
        assert_eq!(
            KindFilter {
                manual: true,
                quick: true,
                auto: true,
                safety: true,
            }
            .button_label(),
            "All kinds"
        );
        assert_eq!(
            KindFilter {
                manual: true,
                quick: false,
                auto: false,
                safety: false,
            }
            .button_label(),
            "1 of 4 kinds"
        );
        assert_eq!(
            KindFilter {
                manual: false,
                quick: false,
                auto: false,
                safety: false,
            }
            .button_label(),
            "0 of 4 kinds"
        );
    }
}
