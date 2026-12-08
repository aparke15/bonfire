//! The window.

use crate::{
    Shared, WindowCommand,
    app_config::{AppSettings, ConfigFile, EditableConfig},
    autostart,
    hotkeys::Hotkeys,
    hub::{AutoStatus, Hub, HubCommand, LogEntry, LogLevel, QuickAction},
    jobs::{Done, Job, Jobs, Organize, PlanKey},
};
use eframe::egui::{self, Color32, RichText};
use savecore::{
    snapshot::SnapshotKind,
    types::{
        ActivityWarning, CharactersResult, CopyCharacterRequest, DetectGame,
        EffectiveSettingsResult, ListFoldersResult, QuickSelection, QuickSlotsResult,
        RestorePlanResult, RestorePlanWarning, ShowSnapshotResult, SnapshotIntegrity,
        SnapshotSummary, TrashEntry,
    },
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{atomic::Ordering, mpsc::Receiver, mpsc::Sender},
    time::Duration,
};

const RED: Color32 = Color32::from_rgb(200, 60, 60);
const AMBER: Color32 = Color32::from_rgb(200, 140, 40);
const GREEN: Color32 = Color32::from_rgb(70, 160, 90);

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
        match self {
            Self::All => true,
            Self::Unfiled => snapshot.folder.is_none(),
            Self::Folder(name) => snapshot.folder.as_deref() == Some(name.as_str()),
            Self::Trash => false,
        }
    }
}

/// The restore preview the user is looking at.
struct Preview {
    key: PlanKey,
    plan: RestorePlanResult,
    confirmed: bool,
}

struct SettingsForm {
    file: ConfigFile,
    config: EditableConfig,
    error: Option<String>,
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
    settings_form: Option<SettingsForm>,
    error: Option<String>,
    status: String,
    seen_changes: u64,
    #[cfg(windows)]
    _tray: Option<tray_icon::TrayIcon>,
}

impl SaveUiApp {
    pub fn new(cc: &eframe::CreationContext<'_>, deps: AppDeps) -> Self {
        *deps.shared.ctx.lock().unwrap() = Some(cc.egui_ctx.clone());
        #[cfg(windows)]
        let tray = crate::tray::build(
            deps.window_sender.clone(),
            deps.hub.sender(),
            deps.shared.clone(),
        );
        let active_game = deps.hub.settings.lock().unwrap().active_game.clone();
        let error = deps.startup_error.clone();
        let mut app = Self {
            jobs: Jobs::new(deps.shared.clone()),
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
            error,
            status: "Loading games".into(),
            seen_changes: 0,
            #[cfg(windows)]
            _tray: tray,
        };
        app.jobs.spawn(Job::Refresh);
        app
    }

    fn settings(&self) -> AppSettings {
        self.deps.hub.settings.lock().unwrap().clone()
    }

    fn steam_id_for(&self, game: &str) -> Option<String> {
        self.settings().steam_ids.get(game).cloned()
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
        let Some(game) = self.selected_game.clone() else {
            return;
        };
        let steam_id64 = self.steam_id_for(&game);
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
            steam_id64,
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
            let mut file = ConfigFile::load(&path)?;
            let mut config = file.editable();
            change(&mut config.app);
            file.apply(&config)?;
            file.save()?;
            *self.deps.hub.settings.lock().unwrap() = config.app;
            Ok(())
        })();
        match result {
            Ok(()) => self.deps.hub.send(HubCommand::ReloadSettings),
            Err(error) => self.error = Some(format!("couldn't save settings: {error:#}")),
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
                        self.status = format!(
                            "Backed up {game} as {}",
                            backup
                                .snapshot_id
                                .as_deref()
                                .unwrap_or(&backup.snapshot_dir)
                        );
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
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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

impl SaveUiApp {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Soft Souls Saver");
            ui.separator();
            if ui
                .add_enabled(!self.jobs.busy(), egui::Button::new("Refresh"))
                .clicked()
            {
                self.error = None;
                self.jobs.spawn(Job::Refresh);
            }
            let settings_label = if self.view == View::Settings {
                "Back"
            } else {
                "Settings"
            };
            if ui.button(settings_label).clicked() {
                self.view = if self.view == View::Settings {
                    View::Game
                } else {
                    View::Settings
                };
                self.settings_form = None;
            }
            if self.jobs.busy() || self.deps.hub.state.lock().unwrap().busy {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let settings = self.settings();
                let target = settings
                    .active_game
                    .as_deref()
                    .and_then(|slug| self.games.iter().find(|game| game.slug == slug))
                    .map(|game| game.name.clone())
                    .unwrap_or_else(|| "the running game".into());
                let hotkeys = self.deps.hotkeys.borrow();
                ui.label(
                    RichText::new(format!("Hotkeys: {} (for {target})", hotkeys.summary())).weak(),
                )
                .on_hover_text(format!(
                    "{}\n\nHotkeys act on the supported game that is running; when none (or \
                         several) are running, on the game marked \"hotkey target\".",
                    hotkeys.details()
                ));
            });
        });
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let log = self.deps.hub.state.lock().unwrap().log.clone();
        ui.horizontal(|ui| {
            ui.strong("Activity");
            ui.label(RichText::new(&self.status).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let log_file = savecore::Environment::from_process()
                    .data_dir
                    .map(|dir| dir.join(crate::LOG_FILE_NAME));
                if let Some(path) = log_file
                    && ui
                        .small_button("Show log file")
                        .on_hover_text(path.as_str())
                        .clicked()
                {
                    reveal(&path);
                }
                if ui
                    .small_button("Copy")
                    .on_hover_text("Copy the activity shown here")
                    .clicked()
                {
                    ui.ctx().copy_text(log_text(&log));
                }
            });
        });
        if let Some(error) = self.error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(RED, &error);
                if ui.small_button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("log")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // One label for the whole log, so a drag selects across
                // lines and Ctrl+C copies them.
                let mut job = egui::text::LayoutJob::default();
                let font = egui::TextStyle::Body.resolve(ui.style());
                for (i, entry) in log.iter().enumerate() {
                    let color = match entry.level {
                        LogLevel::Info => ui.visuals().text_color(),
                        LogLevel::Warning => AMBER,
                        LogLevel::Error => RED,
                    };
                    let newline = if i + 1 < log.len() { "\n" } else { "" };
                    job.append(
                        &format!("{}  {}{newline}", entry.time, entry.text),
                        0.0,
                        egui::TextFormat::simple(font.clone(), color),
                    );
                }
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).selectable(true))
                    .context_menu(|ui| {
                        if ui.button("Copy all").clicked() {
                            ui.ctx().copy_text(log_text(&log));
                            ui.close();
                        }
                    });
            });
    }

    fn games_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Games");
        ui.add_space(4.0);
        if self.games.is_empty() {
            ui.label("No supported games found in your Steam libraries.");
            return;
        }
        let settings = self.settings();
        let (auto, running) = {
            let state = self.deps.hub.state.lock().unwrap();
            (state.auto.clone(), state.running.clone())
        };
        let games = self.games.clone();
        for game in games {
            let selected = self.selected_game.as_deref() == Some(&game.slug);
            let is_running = running.contains(&game.slug);
            let mut name = RichText::new(&game.name).strong();
            if is_running && !selected {
                name = name.color(GREEN);
            }
            let response = ui.selectable_label(selected, name);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                if is_running {
                    ui.label(
                        RichText::new("RUNNING")
                            .small()
                            .strong()
                            .color(Color32::BLACK)
                            .background_color(GREEN),
                    )
                    .on_hover_text("Hotkeys act on this game while it's the only one running.");
                }
                if settings.active_game.as_deref() == Some(&game.slug) {
                    ui.label(RichText::new("hotkey target").weak());
                }
                match auto.get(&game.slug) {
                    Some(AutoStatus::Watching { .. }) => {
                        ui.label(RichText::new("auto-backup").weak());
                    }
                    Some(AutoStatus::Failed(reason)) => {
                        ui.colored_label(AMBER, "auto-backup off")
                            .on_hover_text(reason);
                    }
                    None => {}
                }
            });
            if response.clicked() {
                self.view = View::Game;
                self.select_game(game.slug.clone());
            }
            ui.add_space(4.0);
        }
    }

    fn game_view(&mut self, ui: &mut egui::Ui) {
        let Some(game) = self.selected_game().cloned() else {
            ui.label("Select a game.");
            return;
        };
        let settings = self.settings();
        ui.heading(&game.name);

        // Steam account picker (only when it matters).
        let accounts = game
            .save_candidates
            .iter()
            .filter(|candidate| candidate.exists)
            .filter_map(|candidate| candidate.steam_id64.clone())
            .collect::<Vec<_>>();
        let chosen = settings.steam_ids.get(&game.slug).cloned();
        if accounts.len() > 1 || chosen.is_some() {
            ui.horizontal(|ui| {
                ui.label("Steam account:");
                let mut pick = chosen.clone();
                egui::ComboBox::from_id_salt("steam_account")
                    .selected_text(pick.clone().unwrap_or_else(|| "choose one".into()))
                    .show_ui(ui, |ui| {
                        for account in &accounts {
                            ui.selectable_value(&mut pick, Some(account.clone()), account);
                        }
                        ui.selectable_value(&mut pick, None, "automatic");
                    });
                if pick != chosen {
                    let slug = game.slug.clone();
                    self.update_app_settings(|app| match pick {
                        Some(id) => {
                            app.steam_ids.insert(slug, id);
                        }
                        None => {
                            app.steam_ids.remove(&slug);
                        }
                    });
                    self.reload_snapshots();
                    if self.tab == GameTab::Characters {
                        self.load_characters(true);
                    }
                }
            });
        }
        let save_dir = game
            .save_candidates
            .iter()
            .find(|candidate| {
                candidate.exists && (chosen.is_none() || candidate.steam_id64 == chosen)
            })
            .map(|candidate| candidate.path.clone());
        ui.label(
            RichText::new(match &save_dir {
                Some(dir) => format!("Saves: {}", display_path(dir)),
                None => "No save folder found yet; play until the game saves once.".into(),
            })
            .weak(),
        );
        ui.add_space(6.0);

        self.practice_controls(ui, &game, &settings);
        ui.separator();
        if game.characters {
            ui.horizontal(|ui| {
                let before = self.tab;
                ui.selectable_value(
                    &mut self.tab,
                    GameTab::Snapshots,
                    RichText::new("Snapshots").strong(),
                );
                ui.selectable_value(
                    &mut self.tab,
                    GameTab::Characters,
                    RichText::new("Characters").strong(),
                );
                if before != self.tab && self.tab == GameTab::Characters {
                    self.load_characters(true);
                    self.load_characters(false);
                }
            });
        } else {
            self.tab = GameTab::Snapshots;
        }
        match self.tab {
            GameTab::Snapshots => self.snapshot_browser(ui, &game),
            GameTab::Characters => self.characters_view(ui, &game),
        }
    }

    fn characters_view(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        ui.label(
            RichText::new(
                "Copy a character from your save or any snapshot into a slot of your save. \
                 Close the game first; your save is kept as a safety snapshot before anything changes.",
            )
            .weak(),
        );
        let running = self
            .deps
            .hub
            .state
            .lock()
            .unwrap()
            .running
            .contains(&game.slug);
        let snapshots = self.snapshots.clone();
        let mut source = self.characters.source.clone();
        let mut source_file = self.characters.source_file.clone();
        let source_name = |id: &Option<String>| match id {
            None => "Your save (live)".to_string(),
            Some(id) => snapshots
                .iter()
                .find(|snapshot| &snapshot.id == id)
                .map(|snapshot| {
                    let mut text = format!("{}  {}", when(snapshot), kind_name(snapshot));
                    if let Some(label) = &snapshot.label {
                        text.push_str(&format!("  “{label}”"));
                    }
                    text
                })
                .unwrap_or_else(|| id.clone()),
        };
        let mut from = self.characters.from;
        let mut to = self.characters.to;
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.strong("Copy from");
            egui::ComboBox::from_id_salt("character_source")
                .width(320.0)
                .selected_text(source_name(&source))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut source, None, source_name(&None));
                    for snapshot in &snapshots {
                        let id = Some(snapshot.id.clone());
                        let text = source_name(&id);
                        ui.selectable_value(&mut source, id, text);
                    }
                });
            match &self.characters.source_slots {
                None => {
                    ui.label("Loading…");
                }
                Some(Err(error)) => {
                    ui.colored_label(AMBER, error);
                }
                Some(Ok(result)) => {
                    if result.files.len() > 1 {
                        let mut file = Some(result.file.clone());
                        egui::ComboBox::from_id_salt("character_source_file")
                            .selected_text(result.file.clone())
                            .show_ui(ui, |ui| {
                                for name in &result.files {
                                    ui.selectable_value(&mut file, Some(name.clone()), name);
                                }
                            });
                        if file.as_deref() != Some(result.file.as_str()) {
                            source_file = file;
                        }
                    }
                    for slot in &result.slots {
                        if !slot.active {
                            continue;
                        }
                        let mut text = format!(
                            "{}. {}  (level {})",
                            slot.slot,
                            slot.name.as_deref().unwrap_or("(unnamed)"),
                            slot.level
                        );
                        if !slot.checksum_ok {
                            text.push_str("  damaged");
                        }
                        let response = ui.add_enabled(
                            slot.checksum_ok,
                            egui::Button::selectable(from == Some(slot.slot), text),
                        );
                        if response.clicked() {
                            from = Some(slot.slot);
                        }
                    }
                    if !result.slots.iter().any(|slot| slot.active) {
                        ui.label("No characters here.");
                    }
                }
            }

            let ui = &mut columns[1];
            ui.strong("Into your save");
            match &self.characters.live_slots {
                None => {
                    ui.label("Loading…");
                }
                Some(Err(error)) => {
                    ui.colored_label(AMBER, error);
                }
                Some(Ok(result)) => {
                    ui.label(RichText::new(&result.file).weak());
                    for slot in &result.slots {
                        let text = if slot.active {
                            format!(
                                "{}. {}  (level {})",
                                slot.slot,
                                slot.name.as_deref().unwrap_or("(unnamed)"),
                                slot.level
                            )
                        } else {
                            format!("{}. empty", slot.slot)
                        };
                        let rich = if slot.active {
                            RichText::new(text)
                        } else {
                            RichText::new(text).weak()
                        };
                        if ui.selectable_label(to == Some(slot.slot), rich).clicked() {
                            to = Some(slot.slot);
                        }
                    }
                }
            }
        });
        if to != self.characters.to {
            self.characters.replace = false;
        }
        self.characters.from = from;
        self.characters.to = to;
        if source != self.characters.source {
            self.characters.source = source;
            self.characters.source_file = None;
            self.load_characters(false);
        } else if source_file != self.characters.source_file {
            self.characters.source_file = source_file;
            self.load_characters(false);
        }

        ui.separator();
        let (Some(Ok(source)), Some(Ok(live))) =
            (&self.characters.source_slots, &self.characters.live_slots)
        else {
            return;
        };
        let (Some(from), Some(to)) = (self.characters.from, self.characters.to) else {
            ui.label("Pick a character on the left and a slot on the right.");
            return;
        };
        let name = source.slots[from - 1]
            .name
            .clone()
            .unwrap_or_else(|| "the character".into());
        let occupant = live.slots[to - 1].active.then(|| {
            live.slots[to - 1]
                .name
                .clone()
                .unwrap_or_else(|| "a character".into())
        });
        ui.label(format!("Copy {name} into slot {to} of your save."));
        if source.steam_id64 != live.steam_id64 {
            ui.label(
                RichText::new(format!(
                    "This character belongs to another Steam account ({}); it will be moved to yours ({}).",
                    source.steam_id64, live.steam_id64
                ))
                .color(AMBER),
            );
        }
        if source.file != live.file && !live.files.contains(&source.file) {
            ui.colored_label(AMBER, format!("Your save has no {}.", source.file));
        }
        if let Some(occupant) = &occupant {
            ui.checkbox(
                &mut self.characters.replace,
                format!("Replace {occupant} (kept in the safety snapshot)"),
            );
        }
        if running {
            ui.colored_label(AMBER, "Close the game first.");
        }
        let ready =
            !running && (occupant.is_none() || self.characters.replace) && !self.jobs.busy();
        if ui
            .add_enabled(ready, egui::Button::new("Copy character"))
            .clicked()
        {
            self.jobs.spawn(Job::CopyCharacter(CopyCharacterRequest {
                game_slug: game.slug.clone(),
                from_snapshot: self.characters.source.clone(),
                from_file: Some(source.file.clone()),
                from_slot: from,
                to_file: None,
                to_slot: to,
                steam_id64: self.steam_id_for(&game.slug),
                replace: occupant.is_some() && self.characters.replace,
            }));
        }
    }

    fn practice_controls(&mut self, ui: &mut egui::Ui, game: &DetectGame, settings: &AppSettings) {
        let hub_busy = self.deps.hub.state.lock().unwrap().busy;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!hub_busy, egui::Button::new("Quicksave"))
                .on_hover_text(format!("Hotkey: {}", settings.quicksave_key))
                .clicked()
            {
                self.deps.hub.send(HubCommand::QuickFor {
                    action: QuickAction::Quicksave,
                    game: game.slug.clone(),
                });
            }
            let can_load = self
                .quick
                .as_ref()
                .is_some_and(|quick| quick.current.is_some());
            if ui
                .add_enabled(!hub_busy && can_load, egui::Button::new("Quickload"))
                .on_hover_text(format!(
                    "Hotkey: {}. Do it at the title screen, then load your character.",
                    settings.quickload_key
                ))
                .clicked()
            {
                self.deps.hub.send(HubCommand::QuickFor {
                    action: QuickAction::Quickload,
                    game: game.slug.clone(),
                });
            }
            ui.separator();
            let current = self.quick.as_ref().and_then(|quick| quick.current.clone());
            let current_when = current.as_ref().map(|id| {
                self.snapshots
                    .iter()
                    .find(|snapshot| &snapshot.id == id)
                    .map(when)
                    .unwrap_or_else(|| short_id(id).to_string())
            });
            ui.label(match &current_when {
                Some(when) => format!("Quickload restores {when}"),
                None => "No quicksave yet".into(),
            });
            for (label, selection) in [
                ("Older", QuickSelection::Older),
                ("Newer", QuickSelection::Newer),
                ("Newest", QuickSelection::Newest),
            ] {
                if ui
                    .add_enabled(current.is_some(), egui::Button::new(label).small())
                    .clicked()
                {
                    self.jobs.spawn(Job::SelectQuick {
                        game: game.slug.clone(),
                        selection,
                    });
                }
            }
        });
        ui.horizontal(|ui| {
            let mut auto = settings.auto_backup.contains(&game.slug);
            if ui
                .checkbox(&mut auto, "Auto-backup")
                .on_hover_text("Snapshot the save when it changes and when the game exits, while the app runs.")
                .changed()
            {
                let slug = game.slug.clone();
                self.update_app_settings(|app| {
                    app.auto_backup.retain(|game| game != &slug);
                    if auto {
                        app.auto_backup.push(slug);
                    }
                });
            }
            let mut target = settings.active_game.as_deref() == Some(&game.slug);
            if ui
                .checkbox(&mut target, "Hotkey target")
                .on_hover_text("Hotkeys act on this game when no other supported game is running.")
                .changed()
            {
                let slug = game.slug.clone();
                self.update_app_settings(|app| app.active_game = target.then_some(slug));
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.backup_label)
                    .hint_text("label (optional)")
                    .desired_width(180.0),
            );
            if ui.add_enabled(!self.jobs.busy(), egui::Button::new("Back up now")).clicked() {
                let folder = match &self.folder_view {
                    FolderView::Folder(name) => Some(name.clone()),
                    _ => None,
                };
                self.jobs.spawn(Job::Backup {
                    game: game.slug.clone(),
                    label: self.backup_label.clone(),
                    folder,
                    steam_id64: settings.steam_ids.get(&game.slug).cloned(),
                });
            }
            if let FolderView::Folder(name) = &self.folder_view {
                ui.label(RichText::new(format!("into \"{name}\"")).weak());
            }
        });
    }

    fn snapshot_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        ui.horizontal(|ui| {
            ui.strong("Snapshots");
            ui.separator();
            ui.checkbox(&mut self.filter.manual, "manual");
            ui.checkbox(&mut self.filter.quick, "quick");
            ui.checkbox(&mut self.filter.auto, "auto");
            ui.checkbox(&mut self.filter.safety, "safety");
        });
        self.folder_bar(ui, game);
        if self.folder_view == FolderView::Trash {
            self.trash_browser(ui, game);
            return;
        }
        let current_quick = self.quick.as_ref().and_then(|quick| quick.current.clone());
        let show_folder = self.folder_view == FolderView::All;
        let visible = self
            .snapshots
            .iter()
            .filter(|snapshot| self.filter.shows(snapshot) && self.folder_view.shows(snapshot))
            .cloned()
            .collect::<Vec<_>>();

        ui.columns(2, |columns| {
            egui::ScrollArea::vertical()
                .id_salt("snapshots")
                .auto_shrink([false, false])
                .show(&mut columns[0], |ui| {
                    if visible.is_empty() {
                        ui.label("No snapshots to show.");
                    }
                    for snapshot in &visible {
                        let selected = self.selected_snapshot.as_deref() == Some(&snapshot.id);
                        let mut text = format!("{}  {}", when(snapshot), kind_name(snapshot));
                        if let Some(label) = &snapshot.label {
                            text.push_str(&format!("  “{label}”"));
                        }
                        if show_folder && let Some(folder) = &snapshot.folder {
                            text.push_str(&format!("  [{folder}]"));
                        }
                        if current_quick.as_deref() == Some(&snapshot.id) {
                            text.push_str("  (quickload)");
                        }
                        let mut rich = RichText::new(text);
                        if !snapshot.warnings.is_empty() {
                            rich = rich.color(AMBER);
                        }
                        if ui.selectable_label(selected, rich).clicked() {
                            self.select_snapshot(Some(snapshot.id.clone()));
                        }
                    }
                });
            egui::ScrollArea::vertical()
                .id_salt("details")
                .auto_shrink([false, false])
                .show(&mut columns[1], |ui| self.details_pane(ui, game));
        });
    }

    /// All / Unfiled / each folder / Trash, plus folder management.
    fn folder_bar(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let folders = self
            .folders
            .as_ref()
            .map(|folders| folders.folders.clone())
            .unwrap_or_default();
        let unfiled = self
            .folders
            .as_ref()
            .map_or(0, |folders| folders.unfiled_count);
        let mut choice = None;
        ui.horizontal_wrapped(|ui| {
            let mut tab = |ui: &mut egui::Ui, view: FolderView, text: String| {
                if ui
                    .selectable_label(self.folder_view == view, text)
                    .clicked()
                {
                    choice = Some(view);
                }
            };
            tab(
                ui,
                FolderView::All,
                format!("All ({})", self.snapshots.len()),
            );
            tab(ui, FolderView::Unfiled, format!("Unfiled ({unfiled})"));
            for folder in &folders {
                tab(
                    ui,
                    FolderView::Folder(folder.name.clone()),
                    format!("{} ({})", folder.name, folder.snapshot_count),
                );
            }
            tab(
                ui,
                FolderView::Trash,
                format!("Trash ({})", self.trash.len()),
            );
            ui.separator();
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.new_folder)
                    .hint_text("new folder")
                    .desired_width(110.0),
            );
            let entered =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(
                    !self.new_folder.trim().is_empty(),
                    egui::Button::new("Add folder"),
                )
                .clicked()
                || entered)
                && !self.new_folder.trim().is_empty()
            {
                self.jobs.spawn(Job::Organize {
                    game: game.slug.clone(),
                    action: Organize::CreateFolder {
                        name: std::mem::take(&mut self.new_folder),
                    },
                });
            }
        });
        if let Some(view) = choice
            && view != self.folder_view
        {
            self.folder_view = view;
            self.folder_rename = None;
            self.confirm_forever = false;
        }

        let FolderView::Folder(name) = self.folder_view.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            match &mut self.folder_rename {
                Some(new_name) => {
                    ui.add(egui::TextEdit::singleline(new_name).desired_width(160.0));
                    if ui.button("Save name").clicked() {
                        let to = new_name.clone();
                        self.folder_rename = None;
                        if !to.trim().is_empty() && to.trim() != name {
                            self.folder_view = FolderView::Folder(to.trim().to_string());
                            self.jobs.spawn(Job::Organize {
                                game: game.slug.clone(),
                                action: Organize::RenameFolder { from: name.clone(), to },
                            });
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.folder_rename = None;
                    }
                }
                None => {
                    if ui.small_button("Rename folder").clicked() {
                        self.folder_rename = Some(name.clone());
                    }
                    if ui
                        .small_button("Remove folder")
                        .on_hover_text("Its snapshots stay, unfiled.")
                        .clicked()
                    {
                        self.folder_view = FolderView::All;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::RemoveFolder { name: name.clone() },
                        });
                    }
                    ui.label(
                        RichText::new("Backups made here go into this folder. Filed snapshots are never rotated out.")
                            .weak(),
                    );
                }
            }
        });
    }

    fn trash_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let days = self
            .core_settings
            .as_ref()
            .map(|settings| settings.retention.trash_days);
        ui.label(
            RichText::new(match days {
                Some(0) => {
                    "Deleted snapshots stay here until you delete them for good.".to_string()
                }
                Some(days) => format!(
                    "Deleted snapshots stay here for {days} days, then are deleted for good."
                ),
                None => String::new(),
            })
            .weak(),
        );
        let entries = self.trash.clone();
        ui.columns(2, |columns| {
            egui::ScrollArea::vertical()
                .id_salt("trash")
                .auto_shrink([false, false])
                .show(&mut columns[0], |ui| {
                    if entries.is_empty() {
                        ui.label("The trash is empty.");
                    }
                    for entry in &entries {
                        let summary = &entry.summary;
                        let mut text = format!("{}  {}", when(summary), kind_name(summary));
                        if let Some(label) = &summary.label {
                            text.push_str(&format!("  “{label}”"));
                        }
                        let selected = self.selected_trash.as_deref() == Some(&summary.id);
                        if ui.selectable_label(selected, text).clicked() {
                            self.selected_trash = Some(summary.id.clone());
                            self.confirm_forever = false;
                        }
                    }
                });
            let ui = &mut columns[1];
            let selected = self
                .selected_trash
                .as_ref()
                .and_then(|id| entries.iter().find(|entry| &entry.summary.id == id));
            match selected {
                Some(entry) => {
                    let summary = &entry.summary;
                    ui.strong(when(summary));
                    ui.label(RichText::new(&summary.id).weak());
                    ui.label(format!("Kind: {}", kind_name(summary)));
                    if let Some(folder) = &summary.folder {
                        ui.label(format!("Folder: {folder}"));
                    }
                    if let Some(at) = &entry.trashed_at {
                        ui.label(format!("Deleted {}", local_time(at)));
                    }
                    if let Some(at) = &entry.expires_at {
                        ui.label(
                            RichText::new(format!("Deleted for good after {}", local_time(at)))
                                .weak(),
                        );
                    }
                    if ui.button("Restore from trash").clicked() {
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::RestoreFromTrash {
                                id: summary.id.clone(),
                            },
                        });
                    }
                    ui.separator();
                    ui.checkbox(
                        &mut self.confirm_forever,
                        "I understand this can't be undone",
                    );
                    if ui
                        .add_enabled(
                            self.confirm_forever,
                            egui::Button::new(RichText::new("Delete for good").color(RED)),
                        )
                        .clicked()
                    {
                        self.confirm_forever = false;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::DeleteForever {
                                ids: Some(vec![summary.id.clone()]),
                            },
                        });
                    }
                }
                None if !entries.is_empty() => {
                    ui.label("Select a deleted snapshot to restore it.");
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut self.confirm_forever,
                        "I understand this can't be undone",
                    );
                    if ui
                        .add_enabled(
                            self.confirm_forever,
                            egui::Button::new(
                                RichText::new(format!("Empty trash ({})", entries.len()))
                                    .color(RED),
                            ),
                        )
                        .clicked()
                    {
                        self.confirm_forever = false;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::DeleteForever { ids: None },
                        });
                    }
                }
                None => {}
            }
        });
    }

    fn details_pane(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let Some(details) = self.details.clone() else {
            ui.label(if self.selected_snapshot.is_some() {
                "Loading…"
            } else {
                "Select a snapshot."
            });
            return;
        };
        let summary = &details.snapshot;
        ui.strong(when(summary));
        ui.label(RichText::new(&summary.id).weak());
        ui.label(format!("Kind: {}", kind_name(summary)));
        ui.label(match summary.integrity {
            SnapshotIntegrity::Verified => RichText::new("Archive checksum verified").color(GREEN),
            SnapshotIntegrity::Mismatch => {
                RichText::new("Archive doesn't match its checksum").color(RED)
            }
            SnapshotIntegrity::Unchecked => RichText::new("Not checked"),
            SnapshotIntegrity::Unavailable => {
                RichText::new("Incomplete or unreadable snapshot").color(AMBER)
            }
        });
        if let Some(metadata) = &details.metadata {
            if let Some(notes) = &metadata.notes {
                ui.label(format!("Notes: {notes}"));
            }
            if let Some(id) = &metadata.steam_id64 {
                ui.label(RichText::new(format!("Steam account {id}")).weak());
            }
            for file in &metadata.files {
                ui.label(
                    RichText::new(format!("{}  ({} KB)", file.path, file.size.div_ceil(1024)))
                        .weak(),
                );
            }
        }
        for warning in &summary.warnings {
            ui.colored_label(AMBER, format!("{warning:?}"));
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.label_edit)
                    .hint_text("label")
                    .desired_width(160.0),
            );
            if ui.button("Save label").clicked() {
                self.jobs.spawn(Job::Label {
                    id: summary.id.clone(),
                    label: self.label_edit.clone(),
                });
            }
        });
        if details.metadata.is_some() {
            let folders = self
                .folders
                .as_ref()
                .map(|folders| folders.folders.clone())
                .unwrap_or_default();
            let mut target = summary.folder.clone();
            ui.horizontal(|ui| {
                ui.label("Folder");
                egui::ComboBox::from_id_salt("move_to_folder")
                    .selected_text(target.clone().unwrap_or_else(|| "(none)".into()))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut target, None, "(none)");
                        for folder in &folders {
                            ui.selectable_value(
                                &mut target,
                                Some(folder.name.clone()),
                                &folder.name,
                            );
                        }
                    });
                if folders.is_empty() {
                    ui.label(RichText::new("add folders above the list").weak());
                }
            });
            if target != summary.folder {
                // Shown right away; otherwise this frame's stale details
                // would ask again every frame until they reload.
                if let Some(details) = &mut self.details {
                    details.snapshot.folder = target.clone();
                }
                self.jobs.spawn(Job::Organize {
                    game: game.slug.clone(),
                    action: Organize::Move {
                        id: summary.id.clone(),
                        folder: target,
                    },
                });
            }
        }
        if details.metadata.is_some()
            && ui
                .button("Use for quickload")
                .on_hover_text("Quickload will restore this snapshot until you quicksave again.")
                .clicked()
        {
            self.jobs.spawn(Job::SelectQuick {
                game: game.slug.clone(),
                selection: QuickSelection::Snapshot(summary.id.clone()),
            });
        }
        if ui
            .button("Delete")
            .on_hover_text("Moves it to the trash, where you can restore it.")
            .clicked()
        {
            self.jobs.spawn(Job::Organize {
                game: game.slug.clone(),
                action: Organize::Delete {
                    id: summary.id.clone(),
                },
            });
        }
        ui.separator();
        self.restore_section(ui, game, summary);
    }

    fn restore_section(&mut self, ui: &mut egui::Ui, game: &DetectGame, summary: &SnapshotSummary) {
        let running = self
            .deps
            .hub
            .state
            .lock()
            .unwrap()
            .running
            .contains(&game.slug);
        let key = PlanKey {
            game: game.slug.clone(),
            snapshot: summary.id.clone(),
            steam_id64: self.steam_id_for(&game.slug),
            allow_while_running: self
                .preview
                .as_ref()
                .is_some_and(|preview| preview.key.allow_while_running),
        };
        let stale = self.preview.as_ref().is_some_and(|preview| {
            preview.key.game != key.game
                || preview.key.snapshot != key.snapshot
                || preview.key.steam_id64 != key.steam_id64
        });
        if stale {
            self.preview = None;
        }
        if ui
            .add_enabled(!self.jobs.busy(), egui::Button::new("Preview restore"))
            .clicked()
        {
            self.jobs.spawn(Job::Plan(PlanKey {
                allow_while_running: false,
                ..key.clone()
            }));
        }
        let Some(preview) = &mut self.preview else {
            if running {
                ui.label(
                    RichText::new("The game is running: use quickload at the title screen.").weak(),
                );
            }
            return;
        };
        let plan = &preview.plan;
        ui.label(format!(
            "Into: {}",
            plan.restore_destination_path
                .as_deref()
                .unwrap_or("(no save folder found)")
        ));
        for file in &plan.files_to_restore {
            ui.label(RichText::new(format!("{:?} {}", file.action, file.path)).weak());
        }
        if plan.safety_backup_planned {
            ui.label("Your current save is kept as a safety snapshot first.");
        }
        for warning in plan
            .warnings
            .iter()
            .filter(|warning| **warning != RestorePlanWarning::GameRunning)
        {
            let color = if warning.blocks_restore_execution() {
                RED
            } else {
                AMBER
            };
            ui.colored_label(color, warning.message());
        }
        for warning in &plan.activity_warnings {
            let ActivityWarning::GameAppearsRunning { processes } = warning;
            let names = processes
                .iter()
                .map(|p| p.executable.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            ui.colored_label(AMBER, format!("Running: {names}"));
        }
        let mut replan = None;
        if plan.warnings.contains(&RestorePlanWarning::GameRunning)
            || preview.key.allow_while_running
        {
            let mut at_title = preview.key.allow_while_running;
            if ui
                .checkbox(&mut at_title, "The game is at the title screen")
                .on_hover_text(RestorePlanWarning::RestoringWhileRunning.message())
                .changed()
            {
                replan = Some(PlanKey {
                    allow_while_running: at_title,
                    ..preview.key.clone()
                });
            }
            if !at_title {
                ui.colored_label(RED, RestorePlanWarning::GameRunning.message());
            }
        }
        let restorable = plan.blocking_warnings.is_empty();
        ui.add_enabled(
            restorable,
            egui::Checkbox::new(
                &mut preview.confirmed,
                "Replace my current save with this snapshot",
            ),
        );
        let go = ui
            .add_enabled(
                restorable && preview.confirmed && !self.jobs.busy(),
                egui::Button::new("Restore"),
            )
            .clicked();
        let confirmed_key = preview.key.clone();
        if let Some(key) = replan {
            self.preview = None;
            self.jobs.spawn(Job::Plan(key));
        } else if go {
            self.jobs.spawn(Job::Restore(confirmed_key));
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        if self.settings_form.is_none() {
            match self.config_path().and_then(|path| ConfigFile::load(&path)) {
                Ok(file) => {
                    let config = file.editable();
                    self.settings_form = Some(SettingsForm {
                        file,
                        config,
                        error: None,
                    });
                }
                Err(error) => {
                    ui.colored_label(RED, format!("Can't open the settings file: {error:#}"));
                    return;
                }
            }
        }
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.heading("Settings");
        ui.label(RichText::new(format!("Saved to {}", form.file.path)).weak());
        ui.add_space(6.0);
        egui::Grid::new("settings").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            let config = &mut form.config;
            ui.label("Backup folder");
            ui.add(egui::TextEdit::singleline(&mut config.backup_root).hint_text(
                self.core_settings.as_ref().map(|s| s.backup_root.as_str()).unwrap_or("default"),
            ).desired_width(420.0));
            ui.end_row();
            ui.label("Steam folder");
            ui.add(egui::TextEdit::singleline(&mut config.steam_root_override).hint_text("detect automatically").desired_width(420.0));
            ui.end_row();
            ui.label("Keep per game");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut config.retention.quick).range(0..=500).prefix("quick "));
                ui.add(egui::DragValue::new(&mut config.retention.auto).range(0..=500).prefix("auto "));
                ui.add(egui::DragValue::new(&mut config.retention.safety).range(0..=500).prefix("safety "));
                ui.label(RichText::new("(0 keeps all; manual, labeled and filed snapshots are never removed)").weak());
            });
            ui.end_row();
            ui.label("Trash");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut config.retention.trash_days).range(0..=3650).prefix("keep deleted snapshots ").suffix(" days"));
                ui.label(RichText::new("(0 keeps them until you empty the trash)").weak());
            });
            ui.end_row();
            ui.label("Hotkeys");
            ui.horizontal(|ui| {
                ui.checkbox(&mut config.app.hotkeys_enabled, "on");
                ui.label("quicksave");
                ui.add(egui::TextEdit::singleline(&mut config.app.quicksave_key).desired_width(90.0));
                ui.label("quickload");
                ui.add(egui::TextEdit::singleline(&mut config.app.quickload_key).desired_width(90.0));
            });
            ui.end_row();
            ui.label("");
            ui.label(RichText::new("Examples: F5, Ctrl+F9, Alt+Shift+KeyQ. On Wayland desktops with a shortcut portal, you may also need to confirm or bind them in the desktop's settings.").weak());
            ui.end_row();
            ui.label("Notifications");
            ui.vertical(|ui| {
                ui.checkbox(&mut config.app.notifications, "after quicksave and quickload");
                ui.checkbox(&mut config.app.sounds, "play a sound too (fullscreen games hide notifications)");
            });
            ui.end_row();
            ui.label("Window");
            ui.vertical(|ui| {
                ui.checkbox(&mut config.app.close_to_tray, "closing keeps the app running in the tray");
                ui.checkbox(&mut config.app.start_minimized, "start in the tray");
                ui.checkbox(&mut config.app.start_on_login, "start when I log in");
            });
            ui.end_row();
        });
        if let Some(error) = &form.error {
            ui.colored_label(RED, error);
        }
        ui.add_space(8.0);
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            save = ui.button("Save").clicked();
            cancel = ui.button("Cancel").clicked();
        });
        if cancel {
            self.settings_form = None;
            self.view = View::Game;
        } else if save {
            self.save_settings_form();
        }
    }

    fn save_settings_form(&mut self) {
        let Some(form) = self.settings_form.as_mut() else {
            return;
        };
        let before = self.deps.hub.settings.lock().unwrap().clone();
        let config = form.config.clone();
        let result = form
            .file
            .apply(&config)
            .and_then(|()| form.file.save())
            .and_then(|()| {
                if config.app.start_on_login != before.start_on_login {
                    autostart::set_enabled(config.app.start_on_login)?;
                }
                Ok(())
            });
        match result {
            Ok(()) => {
                *self.deps.hub.settings.lock().unwrap() = config.app.clone();
                self.deps.hotkeys.borrow_mut().apply(&config.app);
                self.deps.hub.send(HubCommand::ReloadSettings);
                self.settings_form = None;
                self.view = View::Game;
                self.status = "Settings saved".into();
                self.jobs.spawn(Job::Refresh);
            }
            Err(error) => form.error = Some(format!("{error:#}")),
        }
    }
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

/// A path the way the platform writes it: on Windows, backslashes only
/// (paths are built from templates with `/`, which Windows accepts but
/// looks broken), with doubled separators collapsed.
fn display_path(path: &str) -> String {
    if cfg!(windows) {
        windows_path(path)
    } else {
        path.to_string()
    }
}

fn windows_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        let c = if c == '/' { '\\' } else { c };
        // Keep a leading `\\` (a network path); collapse any other double.
        if c == '\\' && out.ends_with('\\') && out.len() > 1 {
            continue;
        }
        out.push(c);
    }
    out
}

fn log_text(log: &[LogEntry]) -> String {
    log.iter()
        .map(|entry| format!("{}  {}", entry.time, entry.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Shows `path` in the system file manager.
fn reveal(path: &camino::Utf8Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.as_str().replace('/', "\\")))
        .spawn();
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path).as_str())
        .spawn();
    if let Err(error) = result {
        eprintln!("can't open the file manager: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_use_backslashes_only() {
        assert_eq!(
            windows_path(r"G://SteamLibrary\steamapps/common\Lies of P/LiesofP"),
            r"G:\SteamLibrary\steamapps\common\Lies of P\LiesofP"
        );
        assert_eq!(
            windows_path(r"C:\Users\aaron/Documents/NBGI"),
            r"C:\Users\aaron\Documents\NBGI"
        );
        assert_eq!(
            windows_path(r"\\server\share/saves"),
            r"\\server\share\saves"
        );
    }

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
