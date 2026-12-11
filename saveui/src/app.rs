//! The window.

use crate::{
    Shared, WindowCommand,
    app_config::{self, AppSettings},
    hotkeys::Hotkeys,
    hub::{Hub, HubCommand, LogLevel},
    jobs::{Done, Job, Jobs, PlanKey},
    theme::{self, ThemeColors},
    theme_settings::ThemeSettings,
};
use eframe::egui;
use savecore::{
    config::ConfigDocument,
    snapshot::SnapshotKind,
    types::{
        CharactersResult, DetectGame, EffectiveSettingsResult, ListFoldersResult, QuickSlotsResult,
        RestorePlanResult, ShowSnapshotResult, SnapshotFilter, SnapshotSummary, TrashEntry,
    },
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{atomic::Ordering, mpsc::Receiver, mpsc::Sender},
    time::Duration,
};

mod characters;
mod details;
mod game;
mod log;
mod navigator;
mod settings;
mod snapshots;
mod trash;

pub struct AppDeps {
    pub hub: Hub,
    pub shared: Shared,
    pub window_commands: Rc<RefCell<Receiver<WindowCommand>>>,
    pub window_sender: Sender<WindowCommand>,
    pub hotkeys: Rc<RefCell<Hotkeys>>,
    pub startup_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Game,
    Settings,
}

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GameTab {
    #[default]
    Snapshots,
    Characters,
}

/// The Characters tab: copy a character from the live save or a snapshot
/// into a slot of the live save.
#[derive(Default)]
struct CharactersTab {
    /// Snapshot to copy from; `None` is the live save.
    source: Option<String>,
    source_file: Option<String>,
    source_slots: Option<Result<CharactersResult, String>>,
    live_slots: Option<Result<CharactersResult, String>>,
    from: Option<usize>,
    to: Option<usize>,
    replace: bool,
}

/// Which part of a game's snapshots the browser lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FolderView {
    #[default]
    All,
    Unfiled,
    Folder(String),
    Trash,
}

impl FolderView {
    pub fn shows(&self, snapshot: &SnapshotSummary) -> bool {
        let filter = match self {
            Self::All => SnapshotFilter::All,
            Self::Unfiled => SnapshotFilter::Unfiled,
            Self::Folder(name) => SnapshotFilter::Folder(name.clone()),
            Self::Trash => return false,
        };
        filter.matches(snapshot)
    }
}

/// The restore preview the user is looking at.
struct Preview {
    key: PlanKey,
    plan: RestorePlanResult,
    confirmed: bool,
}

pub struct SaveUiApp {
    deps: AppDeps,
    jobs: Jobs,
    view: View,
    tab: GameTab,
    characters: CharactersTab,
    games: Vec<DetectGame>,
    core_settings: Option<EffectiveSettingsResult>,
    selected_game: Option<String>,
    snapshots: Vec<SnapshotSummary>,
    quick: Option<QuickSlotsResult>,
    filter: KindFilter,
    folder_view: FolderView,
    folders: Option<ListFoldersResult>,
    trash: Vec<TrashEntry>,
    selected_trash: Option<String>,
    new_folder: String,
    /// The new name while renaming the folder being viewed.
    folder_rename: Option<String>,
    /// "Delete for good" was ticked for the selected trash entry, or for
    /// emptying the trash.
    confirm_forever: bool,
    selected_snapshot: Option<String>,
    details: Option<ShowSnapshotResult>,
    label_edit: String,
    backup_label: String,
    preview: Option<Preview>,
    settings_form: Option<settings::SettingsForm>,
    theme_settings: ThemeSettings,
    /// The theme on the window; `Some(None)` is **System**.
    shown_theme: Option<Option<ThemeColors>>,
    error: Option<String>,
    status: String,
    seen_changes: u64,
    #[cfg(windows)]
    _tray: Option<tray_icon::TrayIcon>,
}

impl SaveUiApp {
    pub fn new(cc: &eframe::CreationContext<'_>, deps: AppDeps) -> Self {
        *deps.shared.ctx.lock().unwrap() = Some(cc.egui_ctx.clone());
        follow_system_theme(&cc.egui_ctx, &deps.shared);
        #[cfg(windows)]
        let tray = crate::tray::build(
            deps.window_sender.clone(),
            deps.hub.sender(),
            deps.shared.clone(),
        );
        let active_game = deps.hub.settings.lock().unwrap().active_game.clone();
        let error = deps.startup_error.clone();
        let mut app = Self {
            jobs: Jobs::new(deps.shared.clone(), deps.hub.clone()),
            deps,
            view: View::Game,
            tab: GameTab::Snapshots,
            characters: CharactersTab::default(),
            games: Vec::new(),
            core_settings: None,
            selected_game: active_game,
            snapshots: Vec::new(),
            quick: None,
            filter: KindFilter::default(),
            folder_view: FolderView::All,
            folders: None,
            trash: Vec::new(),
            selected_trash: None,
            new_folder: String::new(),
            folder_rename: None,
            confirm_forever: false,
            selected_snapshot: None,
            details: None,
            label_edit: String::new(),
            backup_label: String::new(),
            preview: None,
            settings_form: None,
            theme_settings: ThemeSettings::default(),
            shown_theme: None,
            error,
            status: "Loading games".into(),
            seen_changes: 0,
            #[cfg(windows)]
            _tray: tray,
        };
        app.show_theme(&cc.egui_ctx);
        app.jobs.spawn(Job::Refresh);
        app
    }

    fn settings(&self) -> AppSettings {
        self.deps.hub.settings.lock().unwrap().clone()
    }

    /// The Steam account `[steam_ids]` picks for `game`, as the hub's
    /// context read it.
    fn steam_id_for(&self, game: &str) -> Option<String> {
        let ctx = self.deps.hub.context().ok()?;
        ctx.configured_steam_id64(game).map(str::to_string)
    }

    /// Picks (or, with `None`, clears) the Steam account for `game` in the
    /// core config, then has the hub reload its context, which the picker
    /// and every request read.
    fn set_steam_account(&mut self, game: &str, steam_id64: Option<String>) {
        let result = self
            .config_path()
            .and_then(|path| ConfigDocument::load(&path))
            .and_then(|mut doc| app_config::set_steam_account(&mut doc, game, steam_id64));
        match result {
            Ok(()) => {
                // A preview was planned for the old account.
                self.preview = None;
                self.deps.hub.send(HubCommand::ReloadSettings);
                self.reload_snapshots();
                if self.tab == GameTab::Characters {
                    self.spawn_characters(true, true);
                    if self.characters.source.is_none() {
                        self.spawn_characters(false, true);
                    }
                }
            }
            Err(error) => self.error = Some(format!("couldn't save the Steam account: {error:#}")),
        }
    }

    fn selected_game(&self) -> Option<&DetectGame> {
        let slug = self.selected_game.as_deref()?;
        self.games.iter().find(|game| game.slug == slug)
    }

    fn select_game(&mut self, slug: String) {
        if self.selected_game.as_deref() == Some(&slug) {
            return;
        }
        self.selected_game = Some(slug.clone());
        self.snapshots.clear();
        self.quick = None;
        self.folders = None;
        self.trash.clear();
        self.folder_view = FolderView::All;
        self.selected_trash = None;
        self.folder_rename = None;
        self.confirm_forever = false;
        self.characters = CharactersTab::default();
        if self.tab == GameTab::Characters {
            self.load_characters(true);
            self.load_characters(false);
        }
        self.select_snapshot(None);
        self.jobs.spawn(Job::Snapshots { game: slug });
    }

    fn select_snapshot(&mut self, id: Option<String>) {
        if self.selected_snapshot == id {
            return;
        }
        self.selected_snapshot = id.clone();
        self.details = None;
        self.preview = None;
        self.label_edit.clear();
        if let Some(id) = id {
            self.jobs.spawn(Job::Details { id });
        }
    }

    /// Reads the live save's slots (`live`) or the chosen source's.
    fn load_characters(&mut self, live: bool) {
        self.spawn_characters(live, false);
    }

    fn spawn_characters(&mut self, live: bool, account_changed: bool) {
        let Some(game) = self.selected_game.clone() else {
            return;
        };
        let (snapshot, file) = if live {
            (None, None)
        } else {
            (
                self.characters.source.clone(),
                self.characters.source_file.clone(),
            )
        };
        if live {
            self.characters.live_slots = None;
        } else {
            self.characters.source_slots = None;
            self.characters.from = None;
        }
        self.jobs.spawn(Job::Characters {
            live,
            game,
            snapshot,
            file,
            account_changed,
        });
    }

    fn reload_snapshots(&mut self) {
        if let Some(game) = self.selected_game.clone() {
            self.jobs.spawn(Job::Snapshots { game });
        }
    }

    /// Changes app settings in `config.toml` and tells the hub.
    fn update_app_settings(&mut self, change: impl FnOnce(&mut AppSettings)) {
        let result = (|| -> anyhow::Result<()> {
            let path = self.config_path()?;
            // Only `[app]` changes: the core sections are left as written.
            let mut doc = ConfigDocument::load(&path)?;
            let mut settings = app_config::app_settings(&doc);
            change(&mut settings);
            app_config::set_app_settings(&mut doc, &settings)?;
            doc.save()?;
            *self.deps.hub.settings.lock().unwrap() = settings;
            Ok(())
        })();
        match result {
            Ok(()) => self.deps.hub.send(HubCommand::ReloadSettings),
            Err(error) => self.error = Some(format!("couldn't save settings: {error:#}")),
        }
    }

    /// Puts the theme in the settings on the window, or the one being made in
    /// the builder, if it isn't there yet. The settings also change when the
    /// hub rereads the file.
    fn show_theme(&mut self, ctx: &egui::Context) {
        let colors = if self.view == View::Settings && self.theme_settings.building() {
            // Unreadable colors aren't put on; the last readable ones stay.
            let Some(draft) = self.theme_settings.draft() else {
                return;
            };
            Some(draft)
        } else {
            let settings = self.deps.hub.settings.lock().unwrap();
            theme::find(&settings.theme, &settings.themes)
        };
        if self.shown_theme != Some(colors) {
            theme::apply(ctx, colors.as_ref());
            self.shown_theme = Some(colors);
        }
    }

    fn config_path(&self) -> anyhow::Result<camino::Utf8PathBuf> {
        self.core_settings
            .as_ref()
            .and_then(|settings| settings.config_path.clone())
            .map(camino::Utf8PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("the config file location isn't known yet"))
    }

    fn handle_window_commands(&mut self, ctx: &egui::Context) {
        let commands = self
            .deps
            .window_commands
            .borrow()
            .try_iter()
            .collect::<Vec<_>>();
        for command in commands {
            match command {
                WindowCommand::Show => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                WindowCommand::Quit => {
                    self.deps.shared.quitting.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // Windows can hide the window and keep the event loop (and with it
        // the tray and hotkeys) running. Linux closes it instead; `run`
        // decides there whether the process stays.
        #[cfg(windows)]
        if ctx.input(|input| input.viewport().close_requested())
            && !self.deps.shared.quitting.load(Ordering::SeqCst)
            && self.settings().close_to_tray
            && self.deps.shared.tray_available.load(Ordering::SeqCst)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    fn handle_finished_jobs(&mut self) {
        for done in self.jobs.finished() {
            match done {
                Done::Refresh(Ok((games, settings))) => {
                    self.games = games.games;
                    self.core_settings = Some(settings);
                    self.status = format!("{} game(s) found", self.games.len());
                    let selected_is_known = self
                        .selected_game
                        .as_ref()
                        .is_some_and(|slug| self.games.iter().any(|game| &game.slug == slug));
                    if !selected_is_known {
                        self.selected_game = None;
                        if let Some(first) = self.games.first().map(|game| game.slug.clone()) {
                            self.select_game(first);
                        }
                    } else {
                        self.reload_snapshots();
                    }
                }
                Done::Refresh(Err(error)) => self.error = Some(error),
                Done::Snapshots { game, result } => {
                    if self.selected_game.as_deref() != Some(&game) {
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            self.snapshots = loaded.snapshots;
                            self.quick = Some(loaded.quick);
                            if let FolderView::Folder(name) = &self.folder_view
                                && !loaded
                                    .folders
                                    .folders
                                    .iter()
                                    .any(|folder| &folder.name == name)
                            {
                                self.folder_view = FolderView::All;
                                self.folder_rename = None;
                            }
                            self.folders = Some(loaded.folders);
                            self.trash = loaded.trash;
                            if self.selected_trash.as_ref().is_some_and(|id| {
                                !self.trash.iter().any(|entry| &entry.summary.id == id)
                            }) {
                                self.selected_trash = None;
                                self.confirm_forever = false;
                            }
                            let still_there = self.selected_snapshot.as_ref().is_some_and(|id| {
                                self.snapshots.iter().any(|snapshot| &snapshot.id == id)
                            });
                            if !still_there {
                                self.select_snapshot(None);
                            }
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Done::Details { id, result } => {
                    if self.selected_snapshot.as_deref() != Some(&id) {
                        continue;
                    }
                    match result {
                        Ok(details) => {
                            self.label_edit = details.snapshot.label.clone().unwrap_or_default();
                            self.details = Some(details);
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Done::Backup { game, result } => match result {
                    Ok(backup) => {
                        self.status = format!("Backed up {game} as {}", backup.display_id());
                        self.deps.hub.log(LogLevel::Info, self.status.clone());
                        self.backup_label.clear();
                        self.reload_snapshots();
                    }
                    Err(error) => self.error = Some(format!("backup failed: {error}")),
                },
                Done::Organize { game, result } => match result {
                    Ok(message) => {
                        self.status = message.clone();
                        self.deps
                            .hub
                            .log(LogLevel::Info, format!("{game}: {message}"));
                        self.reload_snapshots();
                    }
                    Err(error) => self.error = Some(error),
                },
                Done::Characters {
                    live,
                    game,
                    snapshot,
                    result,
                } => {
                    if self.selected_game.as_deref() != Some(&game) {
                        continue;
                    }
                    if live {
                        self.characters.live_slots = Some(result);
                    } else if snapshot == self.characters.source {
                        self.characters.source_slots = Some(result);
                    }
                }
                Done::CopyCharacter { game, result } => match result {
                    Ok(result) => {
                        let name = result.name.as_deref().unwrap_or("the character");
                        let mut message =
                            format!("{game}: copied {name} into slot {}", result.to_slot);
                        if let Some(replaced) = &result.replaced {
                            message.push_str(&format!(", replacing {replaced}"));
                        }
                        if let Some(id) = &result.safety_backup {
                            message.push_str(&format!("; previous save kept as {id}"));
                        }
                        self.status = message.clone();
                        self.deps.hub.log(LogLevel::Info, message);
                        self.characters.replace = false;
                        self.load_characters(true);
                        if self.characters.source.is_none() {
                            self.load_characters(false);
                        }
                        self.reload_snapshots();
                    }
                    Err(error) => {
                        self.error = Some(format!("copying the character failed: {error}"))
                    }
                },
                Done::Plan { key, result } => {
                    if self.selected_snapshot.as_deref() != Some(&key.snapshot) {
                        continue;
                    }
                    match result {
                        Ok(plan) => {
                            self.preview = Some(Preview {
                                key,
                                plan,
                                confirmed: false,
                            })
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Done::Restore { key, result } => match result {
                    Ok(result) => {
                        let mut message = format!("Restored {} into {}", key.snapshot, key.game);
                        if let Some(id) = result.safety_backup.and_then(|backup| backup.snapshot_id)
                        {
                            message.push_str(&format!("; previous save kept as {id}"));
                        }
                        self.status = message.clone();
                        self.deps.hub.log(LogLevel::Info, message);
                        self.preview = None;
                        self.reload_snapshots();
                    }
                    Err(error) => {
                        self.error = Some(format!("restore failed: {error}"));
                        self.preview = None;
                    }
                },
                Done::Label { id, result } => match result {
                    Ok(_) => {
                        self.status = format!("Label saved for {id}");
                        self.reload_snapshots();
                    }
                    Err(error) => self.error = Some(error),
                },
                Done::SelectQuick { game, result } => match result {
                    Ok(quick) => {
                        if self.selected_game.as_deref() == Some(&game) {
                            self.quick = Some(quick);
                        }
                    }
                    Err(error) => self.error = Some(error),
                },
            }
        }
    }
}

impl eframe::App for SaveUiApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // What shows before the first frame and while resizing.
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        follow_system_theme(ctx, &self.deps.shared);
        self.show_theme(ctx);
        self.handle_window_commands(ctx);
        self.handle_finished_jobs();
        let changes = self.deps.hub.state.lock().unwrap().snapshots_changed;
        if changes != self.seen_changes {
            self.seen_changes = changes;
            self.reload_snapshots();
        }
        // Running-game indicators come from detection; refresh now and then.
        ctx.request_repaint_after(Duration::from_secs(5));
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(root, |ui| self.top_bar(ui));
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(130.0)
            .show(root, |ui| self.log_panel(ui));
        egui::Panel::left("games")
            .resizable(true)
            .default_size(240.0)
            .show(root, |ui| self.games_panel(ui));
        egui::CentralPanel::default().show(root, |ui| match self.view {
            View::Game => self.game_view(ui),
            View::Settings => self.settings_view(ui),
        });
    }
}

// ---- panels ----

impl SaveUiApp {}

/// Tells egui what the desktop asks for where it can't tell by itself.
fn follow_system_theme(ctx: &egui::Context, shared: &Shared) {
    let scheme = if shared.prefers_light.load(Ordering::SeqCst) {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    ctx.options_mut(|options| options.fallback_theme = scheme);
}

/// Creation time in local time, or the ID for snapshots without metadata.
fn when(snapshot: &SnapshotSummary) -> String {
    snapshot
        .created_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| short_id(&snapshot.id).to_string())
}

/// An RFC 3339 time in local time, for display.
fn local_time(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| at.to_string())
}

fn short_id(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

fn kind_name(snapshot: &SnapshotSummary) -> &'static str {
    match snapshot.kind {
        Some(SnapshotKind::Manual) => "manual",
        Some(SnapshotKind::Quick) => "quick",
        Some(SnapshotKind::Auto) => "auto",
        Some(SnapshotKind::Safety) => "safety",
        None => "incomplete",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::types::SnapshotIntegrity;

    fn summary(kind: Option<SnapshotKind>) -> SnapshotSummary {
        SnapshotSummary {
            id: "ds3/20000101T000000.000Z".into(),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind,
            label: None,
            folder: None,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn default_filter_hides_safety_but_never_incomplete() {
        let filter = KindFilter::default();
        assert!(filter.shows(&summary(Some(SnapshotKind::Quick))));
        assert!(!filter.shows(&summary(Some(SnapshotKind::Safety))));
        assert!(filter.shows(&summary(None)));
    }

    #[test]
    fn short_ids_drop_the_game() {
        assert_eq!(short_id("ds3/20000101T000000.000Z"), "20000101T000000.000Z");
        assert_eq!(short_id("/elsewhere/snap"), "snap");
    }
}
