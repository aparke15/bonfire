//! The snapshot browser.

use super::{
    FolderView, SaveUiApp,
    checkpoint_card::marker_for_game,
    dialogs::Dialog,
    snapshot_menu::MenuContext,
    snapshot_table::{self, QuickSlotState, SnapshotTable, Sort, TableEvent},
};
use crate::{
    file_manager,
    hub::LogLevel,
    jobs::{Job, Organize},
};
use eframe::egui;
use savecore::types::{DetectGame, QuickSelection};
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
    /// Select it and open the Restore dialog.
    OpenRestore {
        id: String,
    },
    /// Select it and edit its label in the details panel.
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
                action: Organize::Delete { id },
            },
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
    pub(super) fn snapshot_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        ui.horizontal(|ui| {
            ui.strong("Snapshots");
            ui.separator();
            ui.checkbox(&mut self.filter.manual, "manual");
            ui.checkbox(&mut self.filter.quick, "quick");
            ui.checkbox(&mut self.filter.auto, "auto");
            ui.checkbox(&mut self.filter.safety, "safety");
        });
        if self.folder_view == FolderView::Trash {
            self.trash_browser(ui, game);
            return;
        }
        let show_folder = self.folder_view == FolderView::All;
        let visible = self
            .snapshots
            .iter()
            .filter(|snapshot| self.filter.shows(snapshot) && self.folder_view.shows(snapshot))
            .cloned()
            .collect::<Vec<_>>();
        let columns = snapshot_table::columns(show_folder);
        let writing = self.jobs.writing() || self.deps.hub.state.lock().unwrap().busy;

        let mut actions = Vec::new();
        let mut select = None;
        {
            let table = SnapshotTable {
                snapshots: &visible,
                columns: &columns,
                sort: Sort::default(),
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
                keys: !self.modal_open(),
            };
            for event in table.show(ui) {
                match event {
                    TableEvent::Select(id) => select = Some(id),
                    TableEvent::Action(action) => actions.push(action),
                }
            }
        }
        self.pending_reveal = None;
        if let Some(id) = select {
            self.select_snapshot(Some(id));
            // Clicking the selected row reopens a closed panel.
            self.details_open = true;
            ui.ctx().request_repaint();
        }
        for action in actions {
            self.dispatch(ui.ctx(), &game.slug, action);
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
            SnapshotAction::StartRename { id } => {
                self.select_snapshot(Some(id));
                self.details_open = true;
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
            Job::Organize { game, action: Organize::Delete { id } }
                if game == "ds3" && id == ID
        ));
    }
}
