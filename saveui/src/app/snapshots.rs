//! The snapshot browser.

use super::{
    FolderView, KindFilter, SaveUiApp,
    checkpoint_card::marker_for_game,
    dialogs::Dialog,
    empty_state,
    snapshot_menu::{MenuContext, WAIT},
    snapshot_table::{self, QuickSlotState, SnapshotTable, Sort, TableEvent},
};
use crate::{
    app_config::{self, AppSettings},
    file_manager,
    hub::LogLevel,
    icons::{self, Icon, Tone},
    jobs::{Job, Organize},
    theme,
};
use eframe::egui::{self, text::CCursorRange};
use savecore::{
    config::ConfigDocument,
    types::{DetectGame, FolderInfo, QuickSelection, SnapshotSummary},
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotEmpty {
    NoSaveFolder,
    NoSnapshots,
    EmptyFolder,
    EmptyLocation,
    NoMatches,
}

fn snapshot_empty_state(
    visible: &[SnapshotSummary],
    snapshots: &[SnapshotSummary],
    view: &FolderView,
    has_save_folder: bool,
) -> Option<SnapshotEmpty> {
    if !visible.is_empty() {
        None
    } else if snapshots.iter().any(|snapshot| view.shows(snapshot)) {
        Some(SnapshotEmpty::NoMatches)
    } else if matches!(view, FolderView::Location(_)) {
        Some(SnapshotEmpty::EmptyLocation)
    } else if *view != FolderView::All {
        Some(SnapshotEmpty::EmptyFolder)
    } else if has_save_folder {
        Some(SnapshotEmpty::NoSnapshots)
    } else {
        Some(SnapshotEmpty::NoSaveFolder)
    }
}

fn first_quicksave_hint(settings: &AppSettings) -> String {
    let key = settings.quicksave_key.trim();
    if settings.hotkeys_enabled && !key.is_empty() {
        format!("Press {key} in game to make your first quicksave.")
    } else {
        "Choose Quicksave to make your first quicksave.".into()
    }
}

/// Capture the target when the user acts, independent of the selection at dispatch.
pub(super) enum SnapshotAction {
    MakeQuickSlot {
        id: String,
    },
    Rename {
        id: String,
        label: String,
    },
    Move {
        id: String,
        folder: Option<String>,
    },
    ResetAttempts {
        id: String,
    },
    Delete {
        id: String,
    },
    /// Select it and open the Restore dialog.
    OpenRestore {
        id: String,
    },
    /// Edit its label in its table row, or in the details panel when the
    /// table doesn't show it.
    StartRename {
        id: String,
    },
    /// Ask for a new folder's name, then move it there.
    MoveToNewFolder {
        id: String,
    },
    /// Open Characters with it as the source.
    CopyCharacterFrom {
        id: String,
    },
    CopyId {
        id: String,
    },
    ShowInFileManager {
        dir: String,
    },
    /// Move every selected snapshot to one folder.
    MoveAll {
        ids: Vec<String>,
        folder: Option<String>,
    },
    /// Move every selected snapshot to the Trash.
    DeleteAll {
        ids: Vec<String>,
    },
    /// Copy the selected snapshots' IDs, one per line.
    CopyIds {
        ids: Vec<String>,
    },
    /// Ask for a location and set it on these snapshots.
    SetLocation {
        ids: Vec<String>,
    },
}

impl SnapshotAction {
    /// The core call this action is, or `None` when the window handles it.
    fn into_job(self, game: &str) -> Option<Job> {
        Some(match self {
            Self::MakeQuickSlot { id } => Job::SelectQuick {
                game: game.to_owned(),
                selection: QuickSelection::Snapshot(id),
            },
            Self::Rename { id, label } => Job::Label { id, label },
            Self::Move { id, folder } => Job::Organize {
                game: game.to_owned(),
                action: Organize::Move { id, folder },
            },
            Self::ResetAttempts { id } => Job::SetAttempts { id, attempts: 0 },
            Self::Delete { id } => Job::Organize {
                game: game.to_owned(),
                action: Organize::Delete { ids: vec![id] },
            },
            Self::MoveAll { ids, folder } => Job::Organize {
                game: game.to_owned(),
                action: Organize::MoveAll { ids, folder },
            },
            Self::DeleteAll { ids } => Job::Organize {
                game: game.to_owned(),
                action: Organize::Delete { ids },
            },
            Self::OpenRestore { .. }
            | Self::StartRename { .. }
            | Self::MoveToNewFolder { .. }
            | Self::CopyCharacterFrom { .. }
            | Self::CopyId { .. }
            | Self::CopyIds { .. }
            | Self::SetLocation { .. }
            | Self::ShowInFileManager { .. } => return None,
        })
    }
}

impl SaveUiApp {
    fn sort_for_game(&self, game: &str) -> Sort {
        self.snapshot_sort.get(game).copied().unwrap_or_default()
    }

    /// Saves `game`'s snapshot table sort order in `config.toml` under
    /// `[app.snapshot_sort]`, outside the Settings draft.
    fn set_game_sort(&mut self, game: &str, sort: Sort) {
        self.snapshot_sort.insert(game.to_owned(), sort);
        let value = sort.as_config();
        let result = (|| -> anyhow::Result<()> {
            let path = self.config_path()?;
            let mut doc = ConfigDocument::load(&path)?;
            app_config::set_snapshot_sort(&mut doc, game, value)?;
            doc.save()?;
            self.deps
                .hub
                .settings
                .lock()
                .unwrap()
                .snapshot_sort
                .insert(game.to_owned(), value.to_owned());
            Ok(())
        })();
        if let Err(error) = result {
            self.log_error(format!("couldn't save the sort order: {error:#}"));
        }
    }

    /// Saves the Kinds filter choice in `config.toml`, outside the Settings
    /// draft.
    pub(super) fn save_kind_filter(&mut self) {
        let kinds = self.filter;
        let result = (|| -> anyhow::Result<()> {
            let path = self.config_path()?;
            let mut doc = ConfigDocument::load(&path)?;
            app_config::set_snapshot_kinds(&mut doc, kinds);
            doc.save()?;
            self.deps.hub.settings.lock().unwrap().snapshot_kinds = kinds;
            Ok(())
        })();
        if let Err(error) = result {
            self.log_error(format!("couldn't save the kind filter: {error:#}"));
        }
    }

    fn snapshot_toolbar(&mut self, ui: &mut egui::Ui) {
        let filter_id = ui.make_persistent_id("snapshot_filter");
        let filter_focused = ui.ctx().memory(|mem| mem.focused() == Some(filter_id));
        if !self.modal_open() && !egui::Popup::is_any_open(ui.ctx()) {
            if (!ui.ctx().text_edit_focused() || filter_focused)
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
            {
                self.focus_filter = true;
            }
            if filter_focused
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.text_filter.clear();
                ui.ctx().memory_mut(|mem| mem.surrender_focus(filter_id));
            } else if !filter_focused
                && !ui.ctx().text_edit_focused()
                && self.rename.is_none()
                && self.selected_snapshot.is_none()
                && !self.text_filter.is_empty()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.text_filter.clear();
            }
        }

        ui.horizontal_wrapped(|ui| {
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::Vec2::splat(icons::SIZE), egui::Sense::hover());
            icons::paint_toned(ui, icon_rect, Icon::Search, Tone::Dim);

            let filter_width = (ui.available_width() - 125.0).clamp(70.0, 200.0);
            let mut edit = egui::TextEdit::singleline(&mut self.text_filter)
                .id(filter_id)
                .hint_text("Filter… (Ctrl+F)")
                .desired_width(filter_width)
                .show(ui);
            let filter_response = edit
                .response
                .response
                .on_hover_text("Filter by label, folder, location, kind or date (Ctrl+F)");
            if std::mem::take(&mut self.focus_filter) {
                filter_response.request_focus();
                edit.state
                    .cursor
                    .set_char_range(Some(CCursorRange::select_all_str(&self.text_filter)));
                edit.state.store(ui.ctx(), filter_response.id);
            }
            if !self.text_filter.is_empty()
                && ui
                    .add(egui::Button::new("✕").frame(false))
                    .on_hover_text("Clear filter (Esc)")
                    .clicked()
            {
                self.text_filter.clear();
            }

            let kinds_button = ui
                .add(egui::Button::new((
                    self.filter.button_label(),
                    icons::atom(Icon::ChevronDown),
                )))
                .on_hover_text("Filter by snapshot kind");
            let mut kinds_changed = false;
            egui::Popup::from_toggle_button_response(&kinds_button)
                .id(ui.make_persistent_id("snapshot_kinds_popover"))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .accessible_name("Snapshot kinds")
                .show(|ui| {
                    let tokens = theme::tokens(ui.ctx());
                    ui.set_min_width(240.0);
                    kinds_changed |= ui.checkbox(&mut self.filter.manual, "Manual").changed();
                    kinds_changed |= ui.checkbox(&mut self.filter.quick, "Quick").changed();
                    kinds_changed |= ui.checkbox(&mut self.filter.auto, "Auto").changed();
                    kinds_changed |= ui.checkbox(&mut self.filter.safety, "Safety").changed();
                    ui.indent("safety_help", |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(
                                    "Taken before a restore or quickload overwrites your save.",
                                )
                                .small()
                                .color(tokens.dim),
                            )
                            .wrap(),
                        );
                    });
                });
            if kinds_changed {
                self.save_kind_filter();
            }
        });
    }

    pub(super) fn snapshot_browser(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        has_save_folder: bool,
        settings: &AppSettings,
    ) {
        // `horizontal` keeps the row one line tall; a bare `with_layout` here
        // spans the whole panel and centres the toolbar halfway down it.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.backup_button(ui, &game.slug);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if self.folder_view == FolderView::Trash {
                        ui.strong("Trash");
                    } else {
                        self.snapshot_toolbar(ui);
                    }
                });
            });
        });
        if self.folder_view == FolderView::Trash {
            self.trash_browser(ui, game);
            return;
        }

        let show_folder = self.folder_view.spans_folders();
        let now = chrono::Local::now().naive_local();
        let after_kind = self
            .snapshots
            .iter()
            .filter(|snapshot| self.filter.shows(snapshot) && self.folder_view.shows(snapshot))
            .cloned()
            .collect::<Vec<_>>();
        let total_in_view = after_kind.len();
        let filter_active = !self.text_filter.trim().is_empty();
        let visible = if filter_active {
            after_kind
                .into_iter()
                .filter(|snapshot| {
                    snapshot_table::matches_text_filter(
                        snapshot,
                        snapshot_table::local_created(snapshot),
                        now,
                        &self.text_filter,
                    )
                })
                .collect::<Vec<_>>()
        } else {
            after_kind
        };
        let columns = snapshot_table::columns(show_folder);
        let sort = self.sort_for_game(&game.slug);
        let writing = self.jobs.writing() || self.deps.hub.state.lock().unwrap().busy;
        let folders: Vec<FolderInfo> = self
            .folders
            .as_ref()
            .map(|folders| folders.folders.clone())
            .unwrap_or_default();

        // The rows in table order, for the selection and the keys.
        let order: Vec<&str> = {
            let quick = QuickSlotState {
                current: self
                    .quick
                    .as_ref()
                    .and_then(|quick| quick.current.as_deref()),
                pending: None,
            };
            snapshot_table::rows(&visible, quick, sort, &folders)
                .iter()
                .map(|row| row.snapshot.id.as_str())
                .collect()
        };
        self.sync_selection(&order);
        let mut menu_selection = self.multi_selection();
        let context = MenuContext {
            folders: &folders,
            characters: game.characters,
            writing,
            selection: &menu_selection,
        };
        self.table_keys(ui, game, &order, context);
        // The keys may have changed the selection.
        menu_selection = self.multi_selection();
        let keys = !self.modal_open();

        let mut actions = Vec::new();
        let mut selection_events = Vec::new();
        let mut sort_changed = None;
        let mut clear_filter = false;
        if let Some(state) = snapshot_empty_state(
            &visible,
            &self.snapshots,
            &self.folder_view,
            has_save_folder,
        ) {
            if self.folders.is_none() && self.jobs.busy() {
                ui.spinner();
            } else {
                self.show_snapshot_empty_state(ui, state, &game.slug, has_save_folder, settings);
            }
        } else {
            if filter_active {
                egui::Panel::bottom("snapshot_table_footer")
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let tokens = theme::tokens(ui.ctx());
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Showing {} of {} ·",
                                    visible.len(),
                                    total_in_view
                                ))
                                .small()
                                .color(tokens.dim),
                            );
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new("Clear filter").small())
                                        .frame(false),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                clear_filter = true;
                            }
                        });
                    });
            }
            let table = SnapshotTable {
                snapshots: &visible,
                columns: &columns,
                sort,
                quick: QuickSlotState {
                    current: self
                        .quick
                        .as_ref()
                        .and_then(|quick| quick.current.as_deref()),
                    pending: self.quick_change.pending(&game.slug),
                },
                marker_icon: marker_for_game(&game.slug),
                selected: self.selected_snapshot.as_deref(),
                reveal: self.pending_reveal.as_deref(),
                menu: MenuContext {
                    folders: &folders,
                    characters: game.characters,
                    writing,
                    selection: &menu_selection,
                },
                keys,
                rename: self.rename.as_mut(),
                follow: self.follow.as_deref(),
                move_menu: self.open_move_menu,
            };
            for event in table.show(ui) {
                match event {
                    TableEvent::Sort(new_sort) => sort_changed = Some(new_sort),
                    TableEvent::Action(action) => actions.push(action),
                    event => selection_events.push(event),
                }
            }
        }
        self.pending_reveal = None;
        self.follow = None;
        self.open_move_menu = false;
        if clear_filter {
            self.text_filter.clear();
        }
        if let Some(new_sort) = sort_changed {
            self.set_game_sort(&game.slug, new_sort);
            if let Some(selected) = self.selected_snapshot.clone() {
                self.pending_reveal = Some(selected);
                ui.ctx().request_repaint();
            }
        }
        for event in selection_events {
            self.table_selection_event(ui.ctx(), &order, event);
        }
        for action in actions {
            self.dispatch(ui.ctx(), &game.slug, action);
        }
    }

    fn show_snapshot_empty_state(
        &mut self,
        ui: &mut egui::Ui,
        state: SnapshotEmpty,
        game: &str,
        has_save_folder: bool,
        settings: &AppSettings,
    ) {
        let enabled = !self.modal_open();
        match state {
            SnapshotEmpty::NoSaveFolder => {
                let refresh = empty_state::show(
                    ui,
                    Icon::Folder,
                    "No save folder yet",
                    "Play until the game saves once, then refresh.",
                    |ui| {
                        ui.add_enabled(enabled && !self.jobs.busy(), egui::Button::new("Refresh"))
                            .clicked()
                    },
                );
                if refresh {
                    self.jobs.spawn(Job::Refresh);
                }
            }
            SnapshotEmpty::NoSnapshots => {
                let busy = self.deps.hub.state.lock().unwrap().busy;
                let quicksave = empty_state::show(
                    ui,
                    marker_for_game(game),
                    crate::APP_TAGLINE,
                    &first_quicksave_hint(settings),
                    |ui| {
                        ui.add_enabled(enabled && !busy, egui::Button::new("Quicksave"))
                            .on_disabled_hover_text(WAIT)
                            .clicked()
                    },
                );
                if quicksave {
                    self.quicksave_for(game);
                }
            }
            SnapshotEmpty::EmptyFolder => {
                let (headline, backup_label) = if self.folder_view == FolderView::Unfiled {
                    ("No unfiled snapshots", "Back up into Unfiled")
                } else {
                    ("This folder is empty", "Back up into this folder")
                };
                let detail = if has_save_folder {
                    "Back up a save here or browse All snapshots."
                } else {
                    "Go to All snapshots to see the rest of this game's backups."
                };
                let (backup, all) = empty_state::show(ui, Icon::Folder, headline, detail, |ui| {
                    let backup = has_save_folder
                        && ui
                            .add_enabled(
                                enabled && !self.backup_busy(),
                                egui::Button::new(backup_label),
                            )
                            .on_disabled_hover_text(WAIT)
                            .clicked();
                    let all = ui
                        .add_enabled(enabled, egui::Button::new("All snapshots"))
                        .clicked();
                    (backup, all)
                });
                if backup {
                    self.backup_here(game);
                }
                if all {
                    self.select_folder_view(FolderView::All);
                }
            }
            SnapshotEmpty::EmptyLocation => {
                let FolderView::Location(name) = &self.folder_view else {
                    return;
                };
                let all = empty_state::show(
                    ui,
                    Icon::Search,
                    &format!("No snapshots at \"{name}\""),
                    "Snapshots you set this location on appear here, whatever folder they're in.",
                    |ui| {
                        ui.add_enabled(enabled, egui::Button::new("All snapshots"))
                            .clicked()
                    },
                );
                if all {
                    self.select_folder_view(FolderView::All);
                }
            }
            SnapshotEmpty::NoMatches => {
                let text_active = !self.text_filter.trim().is_empty();
                let kinds_active = self.filter != KindFilter::ALL;
                let detail = match (text_active, kinds_active) {
                    (true, true) => "Clear the text filter or show all kinds.",
                    (false, true) => "Show all kinds to see snapshots in this view.",
                    _ => "Clear the text filter to see snapshots in this view.",
                };
                let (clear, reset) = empty_state::show(
                    ui,
                    Icon::Search,
                    "No snapshots match the filter",
                    detail,
                    |ui| {
                        let clear = text_active
                            && ui
                                .add_enabled(enabled, egui::Button::new("Clear filter"))
                                .clicked();
                        let reset = kinds_active
                            && ui
                                .add_enabled(enabled, egui::Button::new("Reset kinds"))
                                .clicked();
                        (clear, reset)
                    },
                );
                if clear {
                    self.text_filter.clear();
                }
                if reset {
                    self.filter = KindFilter::ALL;
                    self.save_kind_filter();
                }
            }
        }
    }

    /// Runs a snapshot action, whichever control asked for it.
    pub(super) fn dispatch(&mut self, ctx: &egui::Context, game: &str, action: SnapshotAction) {
        match action {
            SnapshotAction::MakeQuickSlot { ref id }
                if !self
                    .quick_change
                    .start(game, QuickSelection::Snapshot(id.clone())) =>
            {
                self.deps.hub.log(
                    LogLevel::Warning,
                    "Wait for the current quick slot change to finish",
                );
            }
            SnapshotAction::OpenRestore { id } => self.open_restore(game, id),
            SnapshotAction::StartRename { id } => self.start_rename(ctx, game, id),
            SnapshotAction::MoveToNewFolder { id } => {
                self.open_folder_dialog(Dialog::new_folder_for(id));
            }
            SnapshotAction::SetLocation { ids } => self.open_set_location(ids),
            SnapshotAction::CopyCharacterFrom { id } => self.copy_character_from(id),
            SnapshotAction::CopyId { id } => {
                ctx.copy_text(id.clone());
                self.deps
                    .hub
                    .log(LogLevel::Info, format!("Copied the snapshot ID {id}"));
                self.toasts.push_info("Copied snapshot ID");
            }
            SnapshotAction::CopyIds { ids } => {
                ctx.copy_text(ids.join("\n"));
                self.deps
                    .hub
                    .log(LogLevel::Info, format!("Copied {} snapshot IDs", ids.len()));
                self.toasts
                    .push_info(format!("Copied {} snapshot IDs", ids.len()));
            }
            SnapshotAction::ShowInFileManager { dir } => {
                let hub = self.deps.hub.clone();
                std::thread::spawn(move || {
                    if let Err(error) = file_manager::show_item(Path::new(&dir)) {
                        hub.log(
                            LogLevel::Warning,
                            format!("couldn't show {dir} in the file manager: {error}"),
                        );
                    }
                });
            }
            action => {
                match &action {
                    SnapshotAction::Move { id, .. } => self.remember_move(id),
                    SnapshotAction::MoveAll { ids, .. } => {
                        for id in ids {
                            self.remember_move(id);
                        }
                    }
                    SnapshotAction::Rename { id, .. } => self.remember_rename(game, id),
                    SnapshotAction::ResetAttempts { id } => self.remember_reset_attempts(game, id),
                    _ => {}
                }
                if let Some(job) = action.into_job(game) {
                    self.jobs.spawn(job);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{snapshot::SnapshotKind, types::SnapshotIntegrity};

    const ID: &str = "ds3/20000101T000000.000Z";

    #[test]
    fn an_empty_game_prompts_for_a_save_folder_or_a_first_quicksave() {
        assert_eq!(
            snapshot_empty_state(&[], &[], &FolderView::All, false),
            Some(SnapshotEmpty::NoSaveFolder)
        );
        assert_eq!(
            snapshot_empty_state(&[], &[], &FolderView::All, true),
            Some(SnapshotEmpty::NoSnapshots)
        );
    }

    #[test]
    fn a_folder_with_no_snapshots_and_a_filter_with_no_matches_are_distinct() {
        let folder = FolderView::Folder("Practice".into());
        let snapshots = [SnapshotSummary {
            id: ID.into(),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind: Some(SnapshotKind::Quick),
            label: None,
            folder: Some("Practice".into()),
            location: None,
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }];
        assert_eq!(
            snapshot_empty_state(&[], &snapshots, &FolderView::Unfiled, true),
            Some(SnapshotEmpty::EmptyFolder)
        );
        assert_eq!(
            snapshot_empty_state(&[], &snapshots, &folder, true),
            Some(SnapshotEmpty::NoMatches)
        );
        assert_eq!(
            snapshot_empty_state(&[], &snapshots, &FolderView::All, false),
            Some(SnapshotEmpty::NoMatches)
        );
        assert_eq!(
            snapshot_empty_state(&snapshots, &snapshots, &folder, false),
            None
        );
        assert_eq!(
            snapshot_empty_state(
                &[],
                &snapshots,
                &FolderView::Location("Stormhill".into()),
                true
            ),
            Some(SnapshotEmpty::EmptyLocation)
        );
    }

    #[test]
    fn first_quicksave_hint_respects_the_hotkey_setting() {
        let mut settings = AppSettings {
            hotkeys_enabled: true,
            quicksave_key: "Ctrl+F6".into(),
            ..AppSettings::default()
        };
        assert_eq!(
            first_quicksave_hint(&settings),
            "Press Ctrl+F6 in game to make your first quicksave."
        );
        settings.hotkeys_enabled = false;
        assert_eq!(
            first_quicksave_hint(&settings),
            "Choose Quicksave to make your first quicksave."
        );
    }

    #[test]
    fn make_quick_slot_selects_the_target_snapshot() {
        let action = SnapshotAction::MakeQuickSlot { id: ID.into() };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::SelectQuick { game, selection: QuickSelection::Snapshot(id) }
                if game == "ds3" && id == ID
        ));
    }

    #[test]
    fn rename_passes_the_label_through_even_when_clearing_it() {
        for label in ["Bosses", ""] {
            let action = SnapshotAction::Rename {
                id: ID.into(),
                label: label.into(),
            };
            assert!(matches!(
                action.into_job("ds3").unwrap(),
                Job::Label { id, label: saved } if id == ID && saved == label
            ));
        }
    }

    #[test]
    fn move_can_file_or_unfile_a_snapshot() {
        for folder in [Some("Bosses".to_owned()), None] {
            let action = SnapshotAction::Move {
                id: ID.into(),
                folder: folder.clone(),
            };
            assert!(matches!(
                action.into_job("ds3").unwrap(),
                Job::Organize { game, action: Organize::Move { id, folder: target } }
                    if game == "ds3" && id == ID && target == folder
            ));
        }
    }

    #[test]
    fn a_multi_selection_moves_and_deletes_together() {
        let ids = vec![ID.to_owned(), "ds3/20000102T000000.000Z".to_owned()];
        let action = SnapshotAction::MoveAll {
            ids: ids.clone(),
            folder: Some("Bosses".into()),
        };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::Organize { game, action: Organize::MoveAll { ids: moved, folder: Some(folder) } }
                if game == "ds3" && moved == ids && folder == "Bosses"
        ));
        let action = SnapshotAction::DeleteAll { ids: ids.clone() };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::Organize { action: Organize::Delete { ids: deleted }, .. } if deleted == ids
        ));
        assert!(
            SnapshotAction::SetLocation { ids: ids.clone() }
                .into_job("ds3")
                .is_none(),
            "Set location asks for the location first"
        );
        assert!(SnapshotAction::CopyIds { ids }.into_job("ds3").is_none());
    }

    #[test]
    fn delete_moves_the_snapshot_to_the_trash() {
        let action = SnapshotAction::Delete { id: ID.into() };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::Organize { game, action: Organize::Delete { ids } }
                if game == "ds3" && ids == [ID]
        ));
    }

    #[test]
    fn reset_attempts_sets_count_to_zero() {
        let action = SnapshotAction::ResetAttempts { id: ID.into() };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::SetAttempts { id, attempts: 0 } if id == ID
        ));
    }
}
