//! The trash: deleted snapshots on the shared snapshot table, restoring them
//! and deleting them for good.

use super::{
    FolderView, SaveUiApp,
    checkpoint_card::marker_for_game,
    dialogs::Dialog,
    empty_state,
    format::snapshot_name,
    snapshot_menu::WAIT,
    snapshot_table::{Sort, TableEvent, TrashAction, TrashTable},
};
use crate::{
    icons::Icon,
    jobs::{Job, Organize},
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::{DetectGame, TrashEntry};
use std::collections::HashSet;

/// Session-only state for the Trash view.
#[derive(Debug)]
pub(super) struct TrashState {
    /// Current sort in Trash (unsaved; defaults to Deleted, newest first).
    pub sort: Sort,
    /// A trashed snapshot to scroll into view after a re-sort.
    pub reveal: Option<String>,
    /// Snapshot IDs known to have been the quick slot when deleted in this
    /// session, shown with a ghost quick-slot marker.
    pub quick_slots: HashSet<String>,
}

impl Default for TrashState {
    fn default() -> Self {
        Self {
            sort: Sort::trash_default(),
            reveal: None,
            quick_slots: HashSet::new(),
        }
    }
}

impl TrashState {
    pub(super) fn mark_deleted_quick_slot(&mut self, id: &str) {
        self.quick_slots.insert(id.to_owned());
    }

    pub(super) fn clear_ids<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        for id in ids {
            self.quick_slots.remove(id);
        }
    }

    /// Drops remembered quick-slot markers for `game` whose snapshots are no
    /// longer in `entries`, leaving other games' markers alone.
    pub(super) fn prune_for_game(&mut self, game: &str, entries: &[TrashEntry]) {
        self.quick_slots.retain(|id| {
            let belongs_to_game = id.split_once('/').is_some_and(|(slug, _)| slug == game);
            !belongs_to_game || entries.iter().any(|entry| entry.summary.id == *id)
        });
    }
}

/// The retention note in the Trash toolbar.
pub(super) fn retention_note(trash_days: Option<u32>) -> Option<String> {
    match trash_days {
        Some(0) => Some("Snapshots stay in the Trash until you delete them for good.".to_owned()),
        Some(1) => Some("Snapshots are deleted for good after 1 day.".to_owned()),
        Some(days) => Some(format!("Snapshots are deleted for good after {days} days.")),
        None => None,
    }
}

impl SaveUiApp {
    pub(super) fn trash_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let tokens = theme::tokens(ui.ctx());
        let trash_days = self
            .core_settings
            .as_ref()
            .map(|settings| settings.retention.trash_days);
        let note = retention_note(trash_days);
        if self.trash.is_empty() {
            self.trash_state.reveal = None;
            let all = empty_state::show(
                ui,
                Icon::Trash,
                "Trash is empty",
                note.as_deref()
                    .unwrap_or("Deleted snapshots are kept according to Settings → Trash."),
                |ui| {
                    ui.add_enabled(!self.modal_open(), egui::Button::new("All snapshots"))
                        .clicked()
                },
            );
            if all {
                self.select_folder_view(FolderView::All);
            }
            return;
        }
        let writing = self.jobs.writing() || self.deps.hub.state.lock().unwrap().busy;

        let mut open_empty_trash = false;
        egui::Sides::new().shrink_left().show(
            ui,
            |ui| {
                if let Some(note) = note {
                    ui.add(egui::Label::new(RichText::new(note).color(tokens.dim)).truncate());
                }
            },
            |ui| {
                let button = ui.add_enabled(!writing, egui::Button::new("Empty trash…"));
                if button.clicked() {
                    open_empty_trash = true;
                }
                if writing {
                    button.on_disabled_hover_text(WAIT);
                } else {
                    button.on_hover_text("Permanently delete every snapshot in the Trash");
                }
            },
        );
        ui.add_space(4.0);

        let events = TrashTable {
            entries: &self.trash,
            sort: self.trash_state.sort,
            trash_days,
            ghost_quick_slots: &self.trash_state.quick_slots,
            marker_icon: marker_for_game(&game.slug),
            selected: self.selected_trash.as_deref(),
            reveal: self.trash_state.reveal.as_deref(),
            writing,
            keys: !self.modal_open(),
        }
        .show(ui);
        self.trash_state.reveal = None;

        for event in events {
            match event {
                TableEvent::Select(id) => self.selected_trash = Some(id),
                TableEvent::Sort(new_sort) => {
                    self.trash_state.sort = new_sort;
                    if let Some(selected) = self.selected_trash.clone() {
                        self.trash_state.reveal = Some(selected);
                        ui.ctx().request_repaint();
                    }
                }
                TableEvent::TrashAction(TrashAction::Restore { id }) => {
                    self.jobs.spawn(Job::Organize {
                        game: game.slug.clone(),
                        action: Organize::RestoreFromTrash {
                            ids: vec![id],
                            restore_quick_slot: None,
                        },
                    });
                }
                TableEvent::TrashAction(TrashAction::DeleteForever { id }) => {
                    let name = self
                        .trash
                        .iter()
                        .find(|entry| entry.summary.id == id)
                        .map_or_else(|| id.clone(), |entry| snapshot_name(&entry.summary));
                    self.open_folder_dialog(Dialog::delete_forever(id, name));
                }
                _ => {}
            }
        }
        if open_empty_trash {
            self.open_folder_dialog(Dialog::empty_trash(self.trash.len()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::types::{SnapshotIntegrity, SnapshotSummary};

    fn entry(id: &str) -> TrashEntry {
        TrashEntry {
            summary: SnapshotSummary {
                id: id.into(),
                dir: String::new(),
                game_slug: id.split('/').next().unwrap_or("ds3").into(),
                created_at: None,
                kind: None,
                label: None,
                folder: None,
                location: None,
                attempts: 0,
                steam_id64: None,
                file_count: None,
                archive_size: None,
                integrity: SnapshotIntegrity::Unchecked,
                warnings: Vec::new(),
            },
            trashed_at: None,
            expires_at: None,
        }
    }

    #[test]
    fn retention_note_handles_zero_one_many_and_unloaded() {
        assert_eq!(retention_note(None), None);
        assert_eq!(
            retention_note(Some(0)).as_deref(),
            Some("Snapshots stay in the Trash until you delete them for good.")
        );
        assert_eq!(
            retention_note(Some(1)).as_deref(),
            Some("Snapshots are deleted for good after 1 day.")
        );
        assert_eq!(
            retention_note(Some(30)).as_deref(),
            Some("Snapshots are deleted for good after 30 days.")
        );
    }

    #[test]
    fn trash_state_defaults_to_deleted_newest_first_and_prunes_per_game() {
        let mut state = TrashState::default();
        assert_eq!(state.sort, Sort::trash_default());

        state.mark_deleted_quick_slot("ds3/20261210T100000.000Z");
        state.mark_deleted_quick_slot("ds3/20261211T100000.000Z");
        state.mark_deleted_quick_slot("er/20261210T100000.000Z");

        // Reloading DS3's trash keeps only DS3 IDs still in trash and leaves ER alone.
        state.prune_for_game("ds3", &[entry("ds3/20261211T100000.000Z")]);
        assert!(!state.quick_slots.contains("ds3/20261210T100000.000Z"));
        assert!(state.quick_slots.contains("ds3/20261211T100000.000Z"));
        assert!(state.quick_slots.contains("er/20261210T100000.000Z"));

        // Restoring clears the remembered marker so a later non-quick-slot delete won't re-ghost.
        state.clear_ids(["ds3/20261211T100000.000Z"]);
        assert!(!state.quick_slots.contains("ds3/20261211T100000.000Z"));
        assert!(state.quick_slots.contains("er/20261210T100000.000Z"));
    }
}
