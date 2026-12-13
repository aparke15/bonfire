//! The snapshot browser.

use super::{
    FolderView, SaveUiApp,
    checkpoint_card::marker_for_game,
    dialogs::Dialog,
    snapshot_menu::MenuContext,
    snapshot_table::{self, QuickSlotState, SnapshotTable, Sort, TableEvent},
};
use crate::{
    app_config, file_manager,
    hub::LogLevel,
    icons::{self, Icon, Tone},
    jobs::{Job, Organize, PlanKey},
    theme,
};
use eframe::egui::{self, text::CCursorRange};
use savecore::{
    config::ConfigDocument,
    types::{DetectGame, QuickSelection},
};
use std::path::Path;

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
    Delete {
        id: String,
    },
    PreviewRestore(PlanKey),
    Restore(PlanKey),
    /// Select it and preview restoring it.
    OpenRestore {
        id: String,
    },
    /// Select it and edit its label.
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
            Self::Delete { id } => Job::Organize {
                game: game.to_owned(),
                action: Organize::Delete { ids: vec![id] },
            },
            Self::PreviewRestore(key) => Job::Plan(key),
            Self::Restore(key) => Job::Restore(key),
            Self::OpenRestore { .. }
            | Self::StartRename { .. }
            | Self::MoveToNewFolder { .. }
            | Self::CopyCharacterFrom { .. }
            | Self::CopyId { .. }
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
        if self.dialog.is_none() && !egui::Popup::is_any_open(ui.ctx()) {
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
                && self.selected_snapshot.is_none()
                && !self.text_filter.is_empty()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.text_filter.clear();
            }
        }

        ui.horizontal(|ui| {
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::Vec2::splat(icons::SIZE), egui::Sense::hover());
            icons::paint_toned(ui, icon_rect, Icon::Search, Tone::Dim);

            let mut edit = egui::TextEdit::singleline(&mut self.text_filter)
                .id(filter_id)
                .hint_text("Filter… (Ctrl+F)")
                .desired_width(200.0)
                .show(ui);
            let filter_response = edit
                .response
                .response
                .on_hover_text("Filter by label, folder, kind or date (Ctrl+F)");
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

    pub(super) fn snapshot_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        if self.folder_view == FolderView::Trash {
            ui.strong("Trash");
            self.trash_browser(ui, game);
            return;
        }
        self.snapshot_toolbar(ui);

        let show_folder = self.folder_view == FolderView::All;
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

        let mut actions = Vec::new();
        let mut select = None;
        let mut sort_changed = None;
        let mut clear_filter = false;
        ui.columns(2, |columns_ui| {
            if filter_active {
                egui::Panel::bottom("snapshot_table_footer")
                    .frame(egui::Frame::NONE)
                    .show(&mut columns_ui[0], |ui| {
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
                    folders: self
                        .folders
                        .as_ref()
                        .map_or(&[][..], |folders| folders.folders.as_slice()),
                    characters: game.characters,
                    writing,
                },
                keys: self.dialog.is_none(),
                filtered: filter_active,
            };
            for event in table.show(&mut columns_ui[0]) {
                match event {
                    TableEvent::Select(id) => select = Some(id),
                    TableEvent::Sort(new_sort) => sort_changed = Some(new_sort),
                    TableEvent::Action(action) => actions.push(action),
                }
            }
            egui::ScrollArea::vertical()
                .id_salt("details")
                .auto_shrink([false, false])
                .show(&mut columns_ui[1], |ui| {
                    self.details_pane(ui, game, &mut actions)
                });
        });
        self.pending_reveal = None;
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
        if let Some(id) = select {
            self.select_snapshot(Some(id));
        }
        for action in actions {
            self.dispatch(ui.ctx(), &game.slug, action);
        }
    }

    /// Runs a snapshot action, whichever control asked for it.
    fn dispatch(&mut self, ctx: &egui::Context, game: &str, action: SnapshotAction) {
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
            SnapshotAction::OpenRestore { id } => {
                self.select_snapshot(Some(id.clone()));
                self.jobs.spawn(Job::Plan(PlanKey {
                    game: game.to_owned(),
                    snapshot: id,
                    allow_while_running: false,
                }));
            }
            SnapshotAction::StartRename { id } => {
                self.select_snapshot(Some(id));
                self.focus_label = true;
            }
            SnapshotAction::MoveToNewFolder { id } => {
                self.open_folder_dialog(Dialog::new_folder_for(id));
            }
            SnapshotAction::CopyCharacterFrom { id } => self.copy_character_from(id),
            SnapshotAction::CopyId { id } => {
                ctx.copy_text(id.clone());
                self.deps
                    .hub
                    .log(LogLevel::Info, format!("Copied the snapshot ID {id}"));
                self.toasts.push_info("Copied snapshot ID");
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
                    SnapshotAction::Rename { id, .. } => self.remember_rename(game, id),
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

    const ID: &str = "ds3/20000101T000000.000Z";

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
    fn delete_moves_the_snapshot_to_the_trash() {
        let action = SnapshotAction::Delete { id: ID.into() };
        assert!(matches!(
            action.into_job("ds3").unwrap(),
            Job::Organize { game, action: Organize::Delete { ids } }
                if game == "ds3" && ids == [ID]
        ));
    }

    #[test]
    fn preview_and_confirmed_restore_keep_the_exact_plan_key() {
        for allow_while_running in [false, true] {
            let key = PlanKey {
                game: "ds3".into(),
                snapshot: ID.into(),
                allow_while_running,
            };
            assert!(matches!(
                SnapshotAction::PreviewRestore(key.clone()).into_job("ds3").unwrap(),
                Job::Plan(planned) if planned == key
            ));
            assert!(matches!(
                SnapshotAction::Restore(key.clone()).into_job("ds3").unwrap(),
                Job::Restore(confirmed) if confirmed == key
            ));
        }
    }
}
