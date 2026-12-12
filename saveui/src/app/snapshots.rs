//! The snapshot browser.

use super::{
    FolderView, SaveUiApp,
    format::{kind_name, when},
};
use crate::{
    jobs::{Job, Organize, PlanKey},
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::{DetectGame, QuickSelection};

/// Capture the target when the user acts, independent of the selection at dispatch.
pub(super) enum SnapshotAction {
    MakeQuickSlot { id: String },
    Rename { id: String, label: String },
    Move { id: String, folder: Option<String> },
    Delete { id: String },
    PreviewRestore(PlanKey),
    Restore(PlanKey),
}

impl SnapshotAction {
    fn into_job(self, game: &str) -> Job {
        match self {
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
            Self::PreviewRestore(key) => Job::Plan(key),
            Self::Restore(key) => Job::Restore(key),
        }
    }
}

impl SaveUiApp {
    pub(super) fn snapshot_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let colors = theme::tokens(ui.ctx());
        ui.horizontal(|ui| {
            ui.strong("Snapshots");
            ui.separator();
            ui.checkbox(&mut self.filter.manual, "manual");
            ui.checkbox(&mut self.filter.quick, "quick");
            ui.checkbox(&mut self.filter.auto, "auto");
            ui.checkbox(&mut self.filter.safety, "safety");
        });
        self.folder_toolbar(ui);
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

        let mut actions = Vec::new();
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
                            rich = rich.color(colors.warn);
                        }
                        if ui.selectable_label(selected, rich).clicked() {
                            self.select_snapshot(Some(snapshot.id.clone()));
                        }
                    }
                });
            egui::ScrollArea::vertical()
                .id_salt("details")
                .auto_shrink([false, false])
                .show(&mut columns[1], |ui| {
                    self.details_pane(ui, game, &mut actions)
                });
        });
        for action in actions {
            self.jobs.spawn(action.into_job(&game.slug));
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
            action.into_job("ds3"),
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
                action.into_job("ds3"),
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
                action.into_job("ds3"),
                Job::Organize { game, action: Organize::Move { id, folder: target } }
                    if game == "ds3" && id == ID && target == folder
            ));
        }
    }

    #[test]
    fn delete_moves_the_snapshot_to_the_trash() {
        let action = SnapshotAction::Delete { id: ID.into() };
        assert!(matches!(
            action.into_job("ds3"),
            Job::Organize { game, action: Organize::Delete { id } }
                if game == "ds3" && id == ID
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
                SnapshotAction::PreviewRestore(key.clone()).into_job("ds3"),
                Job::Plan(planned) if planned == key
            ));
            assert!(matches!(
                SnapshotAction::Restore(key.clone()).into_job("ds3"),
                Job::Restore(confirmed) if confirmed == key
            ));
        }
    }
}
