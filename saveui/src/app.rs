//! The window.

pub use crate::app_config::KindFilter;
use crate::{
    Shared, WindowCommand,
    app_config::{self, AppSettings},
    hotkeys::Hotkeys,
    hub::{Hub, HubCommand, LogLevel},
    jobs::{Done, Job, Jobs},
    theme::{self, ThemeColors},
    theme_settings::ThemeSettings,
};
use eframe::egui;
use savecore::{
    config::ConfigDocument,
    types::{
        CharactersResult, DetectGame, EffectiveSettingsResult, ListFoldersResult, QuickSlotsResult,
        ShowSnapshotResult, SnapshotFilter, SnapshotSummary, TrashEntry,
    },
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{atomic::Ordering, mpsc::Receiver, mpsc::Sender},
    time::{Duration, Instant},
};

mod backup;
mod characters;
pub mod checkpoint_card;
mod details;
mod dialogs;
mod empty_state;
mod format;
mod game;
mod keys;
mod log;
mod navigator;
mod restore;
mod selection;
mod settings;
mod snapshot_list;
mod snapshot_menu;
mod snapshot_table;
mod snapshots;
mod toasts;
mod trash;
use characters::CharacterRead;

pub struct AppDeps {
    pub hub: Hub,
    pub shared: Shared,
    pub window_commands: Rc<RefCell<Receiver<WindowCommand>>>,
    pub window_sender: Sender<WindowCommand>,
    pub hotkeys: Rc<RefCell<Hotkeys>>,
    pub startup_error: Option<String>,
    /// The hub built its context just before this window opened (at
    /// startup), so the first refresh uses it instead of building another.
    pub fresh_context: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Game,
    Settings,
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
    /// The live save's file last asked for, which is the one a copy writes;
    /// `None` is the main one.
    live_file: Option<String>,
    from: Option<usize>,
    to: Option<usize>,
    replace: bool,
}

/// Which part of a game's snapshots the browser lists.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum FolderView {
    #[default]
    All,
    Unfiled,
    Folder(String),
    /// Every snapshot at this location, across folders.
    Location(String),
    Trash,
}

impl FolderView {
    pub fn shows(&self, snapshot: &SnapshotSummary) -> bool {
        let filter = match self {
            Self::All => SnapshotFilter::All,
            Self::Unfiled => SnapshotFilter::Unfiled,
            Self::Folder(name) => SnapshotFilter::Folder(name.clone()),
            Self::Location(name) => SnapshotFilter::Location(name.clone()),
            Self::Trash => return false,
        };
        filter.matches(snapshot)
    }

    /// Rows can come from several folders, so the table shows the Folder
    /// column.
    pub fn spans_folders(&self) -> bool {
        matches!(self, Self::All | Self::Location(_))
    }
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
    /// Changed only through its methods, so what is worked out from it
    /// (see `table_rows`) can tell when it changed.
    snapshots: snapshot_list::SnapshotList,
    snapshot_request: u64,
    quick: Option<QuickSlotsResult>,
    /// A quick slot change the core hasn't confirmed yet.
    quick_change: snapshot_table::QuickSlotChange,
    /// A snapshot to scroll into view. The snapshot table consumes it.
    pub(super) pending_reveal: Option<String>,
    filter: KindFilter,
    text_filter: String,
    focus_filter: bool,
    snapshot_sort: BTreeMap<String, snapshot_table::Sort>,
    folder_view: FolderView,
    folders: Option<ListFoldersResult>,
    trash: Vec<TrashEntry>,
    selected_trash: Option<String>,
    trash_state: trash::TrashState,
    dialog: Option<dialogs::Dialog>,
    /// The Restore dialog, open over everything else.
    restore: Option<restore::RestoreDialog>,
    /// The newest plan the Restore dialog asked for.
    plan_request: u64,
    /// The primary selected snapshot: the one the details panel and
    /// single-snapshot actions use. Always one of `selection`.
    selected_snapshot: Option<String>,
    /// Every selected snapshot (Ctrl-click, Shift-click, Ctrl+A).
    selection: selection::Selection,
    /// The snapshot table's rows, by ID, in the order last drawn.
    table_order: Vec<String>,
    /// The snapshot table's rows, filtered and sorted once for each change
    /// of the snapshots, the filters or the sort rather than every frame.
    table_rows: snapshot_table::RowCache,
    /// The label being edited in its table cell.
    rename: Option<selection::InlineRename>,
    /// A snapshot the table keeps in view after the keyboard moved to it.
    follow: Option<String>,
    /// The M key asked for the Move to menu at the selected row.
    open_move_menu: bool,
    /// The details panel is open (while a snapshot is selected).
    details_open: bool,
    details: Option<ShowSnapshotResult>,
    /// Which details answers are still wanted, and the one archive hash.
    inspector: details::Inspector,
    label_edit: String,
    /// Rename was chosen: focus the details panel's label field.
    focus_label: bool,
    backup_dialog: Option<backup::BackupDialog>,
    pending_backup_selection: Option<backup::BackupSelection>,
    settings_form: Option<settings::SettingsForm>,
    settings_open_section: settings::SettingsSection,
    theme_settings: ThemeSettings,
    /// The theme on the window; `Some(None)` is **System**.
    shown_theme: Option<Option<ThemeColors>>,
    activity_open: bool,
    activity_filter: Option<LogLevel>,
    seen_changes: u64,
    seen_quick_seq: u64,
    /// Active checkpoint-card flash `(game_slug, landed_at)`.
    card_flash: Option<(String, Instant)>,
    toasts: toasts::Toasts,
    game_art: crate::game_art::GameArtCache,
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
        let (active_game, filter, snapshot_sort) = {
            let settings = deps.hub.settings.lock().unwrap();
            let sort = settings
                .snapshot_sort
                .iter()
                .map(|(game, raw)| (game.clone(), snapshot_table::Sort::from_config(raw)))
                .collect();
            (settings.active_game.clone(), settings.snapshot_kinds, sort)
        };
        let seen_quick_seq = deps
            .hub
            .state
            .lock()
            .unwrap()
            .last_quick
            .as_ref()
            .map_or(0, |event| event.seq);
        if let Some(error) = &deps.startup_error {
            deps.hub.log(LogLevel::Error, error);
        }
        let shared_for_art = deps.shared.clone();
        let mut app = Self {
            jobs: Jobs::new(deps.shared.clone(), deps.hub.clone()),
            deps,
            view: View::Game,
            tab: GameTab::Snapshots,
            characters: CharactersTab::default(),
            games: Vec::new(),
            core_settings: None,
            selected_game: active_game,
            snapshots: Default::default(),
            snapshot_request: 0,
            quick: None,
            quick_change: Default::default(),
            pending_reveal: None,
            filter,
            text_filter: String::new(),
            focus_filter: false,
            snapshot_sort,
            folder_view: FolderView::All,
            folders: None,
            trash: Vec::new(),
            selected_trash: None,
            trash_state: trash::TrashState::default(),
            dialog: None,
            restore: None,
            plan_request: 0,
            selected_snapshot: None,
            selection: Default::default(),
            table_order: Vec::new(),
            table_rows: Default::default(),
            rename: None,
            follow: None,
            open_move_menu: false,
            details_open: false,
            details: None,
            inspector: Default::default(),
            label_edit: String::new(),
            focus_label: false,
            backup_dialog: None,
            pending_backup_selection: None,
            settings_form: None,
            settings_open_section: settings::SettingsSection::default(),
            theme_settings: ThemeSettings::default(),
            shown_theme: None,
            activity_open: false,
            activity_filter: None,
            seen_changes: 0,
            seen_quick_seq,
            card_flash: None,
            toasts: toasts::Toasts::default(),
            game_art: crate::game_art::GameArtCache::new(shared_for_art),
            #[cfg(windows)]
            _tray: tray,
        };
        app.show_theme(&cc.egui_ctx);
        let first_refresh = if app.deps.fresh_context {
            Job::Detect
        } else {
            Job::Refresh
        };
        app.jobs.spawn(first_refresh);
        app
    }

    fn settings(&self) -> AppSettings {
        self.deps.hub.settings.lock().unwrap().clone()
    }

    /// The Steam account `[steam_ids]` picks for `game`, as the hub's
    /// context read it. Asked every frame, so it doesn't clone the context.
    fn steam_id_for(&self, game: &str) -> Option<String> {
        self.deps.hub.configured_steam_id64(game)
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
                // A restore was planned for the old account.
                self.invalidate_restore_plan();
                self.deps.hub.send(HubCommand::ReloadSettings);
                self.reload_snapshots();
                if self.tab == GameTab::Characters {
                    let from_live = self.characters.source.is_none();
                    self.spawn_characters(true, from_live, true);
                }
            }
            Err(error) => self.log_error(format!("couldn't save the Steam account: {error:#}")),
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
        self.pending_reveal = None;
        self.folders = None;
        self.trash.clear();
        self.folder_view = FolderView::All;
        self.text_filter.clear();
        self.selected_trash = None;
        self.trash_state.reveal = None;
        self.dialog = None;
        self.restore = None;
        self.rename = None;
        self.table_order.clear();
        self.backup_dialog = None;
        self.characters = CharactersTab::default();
        if self.tab == GameTab::Characters {
            self.load_characters(true, true);
        }
        self.select_snapshot(None);
        self.reload_snapshots();
    }

    /// Selects just this snapshot (opening the details panel) or none. Only
    /// its metadata is read: the panel verifies the archive once it shows it.
    fn select_snapshot(&mut self, id: Option<String>) {
        self.selection.reset(id.as_deref());
        self.focus_snapshot(id);
    }

    /// Makes `id` the primary selected snapshot, which the details panel
    /// shows, leaving the rest of the selection as it is.
    fn focus_snapshot(&mut self, id: Option<String>) {
        if self.selected_snapshot == id {
            return;
        }
        self.selected_snapshot = id.clone();
        self.details_open = id.is_some();
        self.details = None;
        self.label_edit.clear();
        self.focus_label = false;
        if self
            .restore
            .as_ref()
            .is_some_and(|dialog| !dialog.restoring() && Some(dialog.snapshot()) != id.as_deref())
        {
            self.restore = None;
        }
        if let Some(job) = self.inspector.select(id.as_deref()) {
            self.jobs.spawn(job);
        }
    }

    /// A dialog is open, so the window's own keys wait.
    fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.restore.is_some() || self.backup_dialog.is_some()
    }

    /// Selects `id` and asks the snapshot table/list to scroll it into view,
    /// switching back to Snapshots / All snapshots and enabling its kind if a
    /// filter currently hides it.
    pub(super) fn reveal_snapshot(&mut self, id: String) {
        self.tab = GameTab::Snapshots;
        if let Some(snapshot) = self.snapshots.iter().find(|s| s.id == id).cloned() {
            if !self.folder_view.shows(&snapshot) {
                self.folder_view = FolderView::All;
            }
            let before = self.filter;
            self.filter.ensure_shows(&snapshot);
            if self.filter != before {
                self.save_kind_filter();
            }
            if !self.text_filter.trim().is_empty()
                && !snapshot_table::matches_text_filter(
                    &snapshot,
                    snapshot_table::local_created(&snapshot),
                    chrono::Local::now().naive_local(),
                    &self.text_filter,
                )
            {
                self.text_filter.clear();
            }
        } else if self.folder_view == FolderView::Trash {
            self.folder_view = FolderView::All;
        }
        self.select_snapshot(Some(id.clone()));
        self.pending_reveal = Some(id);
    }

    /// Reads the live save's slots (`live`) and the chosen source's
    /// (`source`); see [`CharactersTab::start_reads`].
    fn load_characters(&mut self, live: bool, source: bool) {
        self.spawn_characters(live, source, false);
    }

    fn spawn_characters(&mut self, live: bool, source: bool, account_changed: bool) {
        let reads = self.characters.start_reads(live, source);
        self.spawn_character_reads(reads, account_changed);
    }

    fn spawn_character_reads(
        &mut self,
        reads: impl IntoIterator<Item = CharacterRead>,
        account_changed: bool,
    ) {
        let Some(game) = self.selected_game.clone() else {
            return;
        };
        for read in reads {
            self.jobs.spawn(Job::Characters {
                live: read.live,
                game: game.clone(),
                snapshot: read.snapshot,
                file: read.file,
                account_changed,
            });
        }
    }

    fn reload_snapshots(&mut self) {
        if let Some(game) = self.selected_game.clone() {
            // An older read can finish after a folder write and its refresh.
            self.snapshot_request += 1;
            self.jobs.spawn(Job::Snapshots {
                game,
                request: self.snapshot_request,
            });
        }
    }

    pub(super) fn apply_attempts_update(&mut self, id: &str, attempts: u32) {
        if let Some(snapshot) = self.snapshots.iter_mut().find(|s| s.id == id) {
            snapshot.attempts = attempts;
        }
        if let Some(quick) = &mut self.quick
            && let Some(snapshot) = quick.quicksaves.iter_mut().find(|s| s.id == id)
        {
            snapshot.attempts = attempts;
        }
        if let Some(details) = &mut self.details
            && details.snapshot.id == id
        {
            details.snapshot.attempts = attempts;
            if let Some(metadata) = &mut details.metadata {
                metadata.attempts = attempts;
            }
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
            Err(error) => self.log_error(format!("couldn't save settings: {error:#}")),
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
                    self.deps.hub.set_window_shown(true);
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
            self.deps.hub.set_window_shown(false);
        }
    }

    fn handle_finished_jobs(&mut self) {
        for done in self.jobs.finished() {
            match done {
                Done::Refresh(Ok((games, settings))) => {
                    self.games = games.games;
                    self.core_settings = Some(settings);
                    self.deps.hub.log(
                        LogLevel::Info,
                        format!("{} game(s) found", self.games.len()),
                    );
                    let selected_is_known = self
                        .selected_game
                        .as_ref()
                        .is_some_and(|slug| self.games.iter().any(|game| &game.slug == slug));
                    if !selected_is_known {
                        self.selected_game = None;
                        self.dialog = None;
                        self.restore = None;
                        self.backup_dialog = None;
                        if let Some(first) = self.games.first().map(|game| game.slug.clone()) {
                            self.select_game(first);
                        }
                    } else {
                        self.reload_snapshots();
                    }
                }
                Done::Refresh(Err(error)) => self.log_error(error),
                Done::Snapshots {
                    game,
                    request,
                    result,
                } => {
                    if request != self.snapshot_request
                        || self.selected_game.as_deref() != Some(&game)
                    {
                        continue;
                    }
                    match result {
                        Ok(loaded) => {
                            self.snapshots = loaded.snapshots.into();
                            self.quick = Some(loaded.quick);
                            if let FolderView::Folder(name) = &self.folder_view
                                && !loaded
                                    .folders
                                    .folders
                                    .iter()
                                    .any(|folder| &folder.name == name)
                            {
                                self.folder_view = FolderView::All;
                            }
                            self.folders = Some(loaded.folders);
                            self.trash = loaded.trash;
                            self.trash_state.prune_for_game(&game, &self.trash);
                            if self.selected_trash.as_ref().is_some_and(|id| {
                                !self.trash.iter().any(|entry| &entry.summary.id == id)
                            }) {
                                self.selected_trash = None;
                            }
                            let still_there = self.selected_snapshot.as_ref().is_some_and(|id| {
                                self.snapshots.iter().any(|snapshot| &snapshot.id == id)
                            });
                            if !still_there {
                                self.select_snapshot(None);
                            }
                            self.finish_backup_selection();
                        }
                        Err(error) => {
                            if let Some(
                                backup::BackupSelection::SelectIfVisible(id)
                                | backup::BackupSelection::Reveal(id),
                            ) = self.pending_backup_selection.take()
                            {
                                self.toasts.push_show_snapshot(id);
                            }
                            self.log_error(error);
                        }
                    }
                }
                Done::Details {
                    id,
                    request,
                    verify,
                    result,
                } => {
                    let (current, next) = self.inspector.finish(request, verify);
                    if let Some(job) = next {
                        self.jobs.spawn(job);
                    }
                    if !current || self.selected_snapshot.as_deref() != Some(&id) {
                        continue;
                    }
                    match result {
                        Ok(details) => self.details = Some(details),
                        Err(error) => self.log_error(error),
                    }
                }
                Done::Backup { game, result } => self.finish_backup(&game, result),
                Done::Organize {
                    game,
                    action,
                    result,
                } => self.finish_organize(&game, &action, result),
                Done::Characters {
                    live,
                    game,
                    snapshot,
                    file,
                    result,
                } => {
                    if self.selected_game.as_deref() != Some(&game) {
                        continue;
                    }
                    let read = CharacterRead {
                        live,
                        snapshot,
                        file,
                    };
                    let next = self.characters.finish_read(read, result);
                    self.spawn_character_reads(next, false);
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
                        self.deps.hub.log(LogLevel::Info, message);
                        self.characters.replace = false;
                        let from_live = self.characters.source.is_none();
                        self.load_characters(true, from_live);
                        self.reload_snapshots();
                    }
                    Err(error) => self.log_error(format!("copying the character failed: {error}")),
                },
                Done::Plan {
                    key,
                    request,
                    result,
                } => self.finish_plan(key, request, result),
                Done::Restore { key, result } => self.finish_restore(key, result),
                Done::Label { id, result } => self.finish_label(&id, result),
                Done::SetAttempts { id, result } => self.finish_set_attempts(&id, result),
                Done::SelectQuick {
                    game,
                    selection,
                    result,
                } => self.finish_select_quick(&game, &selection, result),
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
        let (changes, last_quick) = {
            let state = self.deps.hub.state.lock().unwrap();
            (state.snapshots_changed, state.last_quick.clone())
        };
        if changes != self.seen_changes {
            self.seen_changes = changes;
            self.reload_snapshots();
        }
        if let Some(event) = last_quick
            && event.seq != self.seen_quick_seq
        {
            self.seen_quick_seq = event.seq;
            if self.selected_game.as_deref() == Some(event.game.as_str())
                && let Some((snapshot_id, attempts)) = event.quickload_attempts
            {
                self.apply_attempts_update(&snapshot_id, attempts);
            }
            if event.at.elapsed() < checkpoint_card::FLASH_DURATION {
                self.card_flash = Some((event.game, event.at));
            }
        }
        // Running-game indicators come from detection; refresh now and then.
        ctx.request_repaint_after(Duration::from_secs(5));
        let recording_hotkey = self
            .settings_form
            .as_ref()
            .is_some_and(settings::SettingsForm::is_recording);
        self.folder_shortcut(ctx);
        self.game_keys(ctx, recording_hotkey);
        self.end_stale_rename(ctx);
        self.backup_shortcut(ctx);
        if !self.modal_open()
            && !recording_hotkey
            && !self.theme_settings.building()
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma))
        {
            if self.view == View::Settings {
                self.request_close_settings(settings::CloseTarget::Game);
            } else {
                self.open_settings();
            }
        }
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.bottom_panels(root);
        egui::Panel::left("games")
            .resizable(true)
            .default_size(220.0)
            .size_range(160.0..=320.0)
            .show(root, |ui| self.navigator(ui));
        self.details_panel(root);
        egui::CentralPanel::default().show(root, |ui| match self.view {
            View::Game => self.game_view(ui),
            View::Settings => self.settings_view(ui),
        });
        self.show_folder_dialog(root.ctx());
        self.show_restore_dialog(root.ctx());
        self.show_backup_dialog(root.ctx());
        self.show_toasts(root.ctx());
    }
}

/// Tells egui what the desktop asks for where it can't tell by itself.
fn follow_system_theme(ctx: &egui::Context, shared: &Shared) {
    let scheme = if shared.prefers_light.load(Ordering::SeqCst) {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    ctx.options_mut(|options| options.fallback_theme = scheme);
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{snapshot::SnapshotKind, types::SnapshotIntegrity};

    fn summary(kind: Option<SnapshotKind>) -> SnapshotSummary {
        SnapshotSummary {
            id: "ds3/20000101T000000.000Z".into(),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind,
            label: None,
            folder: None,
            location: None,
            attempts: 0,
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
    fn ensure_shows_enables_hidden_snapshot_kind() {
        let mut filter = KindFilter::default();
        let safety = summary(Some(SnapshotKind::Safety));
        assert!(!filter.shows(&safety));
        filter.ensure_shows(&safety);
        assert!(filter.shows(&safety));
    }
}
