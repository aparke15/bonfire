//! The details pane of the selected snapshot, with its restore section.

use super::{
    SaveUiApp,
    checkpoint_card::marker_for_game,
    format::{kind_name, when},
    snapshots::SnapshotAction,
};
use crate::{
    icons::{self, Tone},
    jobs::PlanKey,
    theme,
};
use eframe::egui::{self, RichText, text::CCursorRange};
use savecore::types::{
    ActivityWarning, DetectGame, RestorePlanWarning, SnapshotIntegrity, SnapshotSummary,
};

impl SaveUiApp {
    pub(super) fn details_pane(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        actions: &mut Vec<SnapshotAction>,
    ) {
        let colors = theme::tokens(ui.ctx());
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
        if self
            .quick
            .as_ref()
            .is_some_and(|quick| quick.current.as_deref() == Some(summary.id.as_str()))
        {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                icons::paint_toned(ui, rect, marker_for_game(&game.slug), Tone::Accent);
                ui.label("Quick slot");
            });
        }
        ui.label(match summary.integrity {
            SnapshotIntegrity::Verified => {
                RichText::new("Archive checksum verified").color(colors.good)
            }
            SnapshotIntegrity::Mismatch => {
                RichText::new("Archive doesn't match its checksum").color(colors.bad)
            }
            SnapshotIntegrity::Unchecked => RichText::new("Not checked"),
            SnapshotIntegrity::Unavailable => {
                RichText::new("Incomplete or unreadable snapshot").color(colors.warn)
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
            ui.colored_label(colors.warn, format!("{warning:?}"));
        }
        ui.horizontal(|ui| {
            let mut edit = egui::TextEdit::singleline(&mut self.label_edit)
                .hint_text("label")
                .desired_width(160.0)
                .show(ui);
            // Rename from the snapshot menu: the label, selected.
            if std::mem::take(&mut self.focus_label) {
                edit.response.response.request_focus();
                edit.state
                    .cursor
                    .set_char_range(Some(CCursorRange::select_all_str(&self.label_edit)));
                edit.state.store(ui.ctx(), edit.response.response.id);
            }
            if ui.button("Save label").clicked() {
                actions.push(SnapshotAction::Rename {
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
                actions.push(SnapshotAction::Move {
                    id: summary.id.clone(),
                    folder: target,
                });
            }
        }
        if details.metadata.is_some()
            && ui
                .button("Use for quickload")
                .on_hover_text("Quickload will restore this snapshot until you quicksave again.")
                .clicked()
        {
            actions.push(SnapshotAction::MakeQuickSlot {
                id: summary.id.clone(),
            });
        }
        if ui
            .button("Delete")
            .on_hover_text("Moves it to the trash, where you can restore it.")
            .clicked()
        {
            actions.push(SnapshotAction::Delete {
                id: summary.id.clone(),
            });
        }
        ui.separator();
        self.restore_section(ui, game, summary, actions);
    }

    fn restore_section(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        summary: &SnapshotSummary,
        actions: &mut Vec<SnapshotAction>,
    ) {
        let colors = theme::tokens(ui.ctx());
        let running = self
            .deps
            .hub
            .state
            .lock()
            .unwrap()
            .running
            .contains(&game.slug);
        let stale = self.preview.as_ref().is_some_and(|preview| {
            preview.key.game != game.slug || preview.key.snapshot != summary.id
        });
        if stale {
            self.preview = None;
        }
        if ui
            .add_enabled(
                !self.jobs.busy() && actions.is_empty(),
                egui::Button::new("Preview restore"),
            )
            .clicked()
        {
            actions.push(SnapshotAction::PreviewRestore(PlanKey {
                game: game.slug.clone(),
                snapshot: summary.id.clone(),
                allow_while_running: false,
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
                colors.bad
            } else {
                colors.warn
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
            ui.colored_label(colors.warn, format!("Running: {names}"));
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
                ui.colored_label(colors.bad, RestorePlanWarning::GameRunning.message());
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
                restorable && preview.confirmed && !self.jobs.busy() && actions.is_empty(),
                egui::Button::new("Restore"),
            )
            .clicked();
        if let Some(key) = replan {
            self.preview = None;
            actions.push(SnapshotAction::PreviewRestore(key));
        } else if go {
            actions.push(SnapshotAction::Restore(preview.key.clone()));
        }
    }
}
