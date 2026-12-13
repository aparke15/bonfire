//! The Restore dialog: the plan for putting a snapshot back over the live
//! save, its warnings, and the confirmation. Restoring runs only with the
//! exact [`PlanKey`] the dialog shows, so what you confirm is what you saw.

use super::{SaveUiApp, format::snapshot_name};
use crate::{
    hub::LogLevel,
    jobs::{Job, Outcome, PlanKey},
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::{ActivityWarning, RestorePlanResult, RestorePlanWarning, RestoreResult};

pub(super) struct RestoreDialog {
    /// What the plan is (being) made for.
    key: PlanKey,
    /// The plan answer the dialog waits for; older ones are dropped.
    request: u64,
    /// The snapshot in a sentence, for the heading.
    name: String,
    plan: Option<RestorePlanResult>,
    /// "Replace my current save with this snapshot" is ticked.
    confirmed: bool,
    /// The restore is running.
    restoring: bool,
    error: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RestoreResponse {
    Close,
    /// Plan again with this key (the title-screen checkbox changed).
    Replan(PlanKey),
    Restore(PlanKey),
}

impl RestoreDialog {
    fn new(key: PlanKey, request: u64, name: String) -> Self {
        Self {
            key,
            request,
            name,
            plan: None,
            confirmed: false,
            restoring: false,
            error: None,
        }
    }

    /// The snapshot being restored.
    pub(super) fn snapshot(&self) -> &str {
        &self.key.snapshot
    }

    pub(super) fn restoring(&self) -> bool {
        self.restoring
    }

    /// Waits for plan `request` of `key`, dropping the plan shown.
    fn replan(&mut self, key: PlanKey, request: u64) {
        self.key = key;
        self.request = request;
        self.plan = None;
        self.confirmed = false;
        self.error = None;
    }

    /// Takes a plan answer. Returns false when it isn't the one the dialog
    /// waits for.
    fn finish_plan(
        &mut self,
        key: &PlanKey,
        request: u64,
        result: Outcome<RestorePlanResult>,
    ) -> bool {
        if request != self.request || *key != self.key {
            return false;
        }
        match result {
            Ok(plan) => {
                self.plan = Some(plan);
                self.confirmed = false;
            }
            Err(error) => self.error = Some(error),
        }
        true
    }

    /// `busy`: some job is running, so Restore waits, as it always has.
    fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<RestoreResponse> {
        let colors = theme::tokens(ctx);
        let modal = egui::Modal::new(egui::Id::unique("restore_dialog")).show(ctx, |ui| {
            // Enter never confirms a restore, whatever has focus.
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            ui.set_width(440.0);
            ui.heading("Restore snapshot");
            ui.label(RichText::new(&self.name).color(colors.dim));
            ui.add_space(6.0);

            let mut replan = None;
            match &self.plan {
                None if self.error.is_none() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking the snapshot…");
                    });
                }
                None => {}
                Some(plan) => {
                    ui.label(format!(
                        "Into: {}",
                        plan.restore_destination_path
                            .as_deref()
                            .unwrap_or("(no save folder found)")
                    ));
                    egui::ScrollArea::vertical()
                        .id_salt("restore_files")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            for file in &plan.files_to_restore {
                                ui.label(
                                    RichText::new(format!("{:?} {}", file.action, file.path))
                                        .color(colors.dim),
                                );
                            }
                        });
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
                    if plan.warnings.contains(&RestorePlanWarning::GameRunning)
                        || self.key.allow_while_running
                    {
                        let mut at_title = self.key.allow_while_running;
                        if ui
                            .add_enabled(
                                !self.restoring,
                                egui::Checkbox::new(
                                    &mut at_title,
                                    "The game is at the title screen",
                                ),
                            )
                            .on_hover_text(RestorePlanWarning::RestoringWhileRunning.message())
                            .changed()
                        {
                            replan = Some(PlanKey {
                                allow_while_running: at_title,
                                ..self.key.clone()
                            });
                        }
                        if !at_title {
                            ui.colored_label(colors.bad, RestorePlanWarning::GameRunning.message());
                        }
                    }
                }
            }
            let restorable = self
                .plan
                .as_ref()
                .is_some_and(|plan| plan.blocking_warnings.is_empty());
            if self.plan.is_some() {
                ui.add_enabled(
                    restorable && !self.restoring,
                    egui::Checkbox::new(
                        &mut self.confirmed,
                        "Replace my current save with this snapshot",
                    ),
                );
            }
            if let Some(error) = &self.error {
                ui.colored_label(colors.bad, error);
            }

            ui.add_space(6.0);
            let (cancel, go) = ui
                .horizontal_wrapped(|ui| {
                    let cancel = ui
                        .add_enabled(!self.restoring, egui::Button::new("Cancel"))
                        .clicked();
                    let go = ui
                        .add_enabled(
                            restorable && self.confirmed && !self.restoring && !busy,
                            egui::Button::new("Restore"),
                        )
                        .clicked();
                    if self.restoring {
                        ui.spinner();
                    }
                    (cancel, go)
                })
                .inner;
            if cancel {
                Some(RestoreResponse::Close)
            } else if let Some(key) = replan {
                Some(RestoreResponse::Replan(key))
            } else if go {
                Some(RestoreResponse::Restore(self.key.clone()))
            } else {
                None
            }
        });
        if modal.should_close() && !self.restoring {
            Some(RestoreResponse::Close)
        } else {
            modal.inner
        }
    }
}

impl SaveUiApp {
    /// Selects snapshot `id` of `game` and opens the Restore dialog for it,
    /// which plans the restore (verifying the archive) right away.
    pub(super) fn open_restore(&mut self, game: &str, id: String) {
        if self.dialog.is_some() || self.restore.is_some() {
            return;
        }
        self.select_snapshot(Some(id.clone()));
        let name = self
            .snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .map_or_else(|| id.clone(), snapshot_name);
        let key = PlanKey {
            game: game.to_owned(),
            snapshot: id,
            allow_while_running: false,
        };
        self.plan_request += 1;
        self.restore = Some(RestoreDialog::new(key.clone(), self.plan_request, name));
        self.jobs.spawn(Job::Plan {
            key,
            request: self.plan_request,
        });
    }

    /// Plans the open Restore dialog's restore again with `key`; the plan
    /// it showed is no longer valid.
    fn replan_restore(&mut self, key: PlanKey) {
        let Some(dialog) = &mut self.restore else {
            return;
        };
        self.plan_request += 1;
        dialog.replan(key.clone(), self.plan_request);
        self.jobs.spawn(Job::Plan {
            key,
            request: self.plan_request,
        });
    }

    /// The Steam account changed: the restore would go somewhere else, so
    /// the plan no longer holds. The dialog closes (a plan still running for
    /// the old account is dropped with it); reopening it plans afresh.
    pub(super) fn invalidate_restore_plan(&mut self) {
        if self
            .restore
            .as_ref()
            .is_some_and(|dialog| !dialog.restoring)
        {
            self.restore = None;
        }
    }

    pub(super) fn show_restore_dialog(&mut self, ctx: &egui::Context) {
        let busy = self.jobs.busy();
        let Some(dialog) = &mut self.restore else {
            return;
        };
        match dialog.show(ctx, busy) {
            Some(RestoreResponse::Close) => self.restore = None,
            Some(RestoreResponse::Replan(key)) => self.replan_restore(key),
            Some(RestoreResponse::Restore(key)) => {
                dialog.restoring = true;
                dialog.error = None;
                self.jobs.spawn(Job::Restore(key));
            }
            None => {}
        }
    }

    pub(super) fn finish_plan(
        &mut self,
        key: PlanKey,
        request: u64,
        result: Outcome<RestorePlanResult>,
    ) {
        // Planning verified the archive: the details panel can say so.
        if let Ok(plan) = &result
            && let Some(details) = &mut self.details
            && details.snapshot.id == key.snapshot
        {
            details.snapshot.integrity = plan.snapshot.integrity;
        }
        let error = result.as_ref().err().cloned();
        let taken = self
            .restore
            .as_mut()
            .is_some_and(|dialog| dialog.finish_plan(&key, request, result));
        if taken && let Some(error) = error {
            self.log_error(error);
        }
    }

    pub(super) fn finish_restore(&mut self, key: PlanKey, result: Outcome<RestoreResult>) {
        let mine = self
            .restore
            .as_ref()
            .is_some_and(|dialog| dialog.restoring && dialog.key == key);
        match result {
            Ok(result) => {
                let mut message = format!("Restored {} into {}", key.snapshot, key.game);
                if let Some(id) = result.safety_backup.and_then(|backup| backup.snapshot_id) {
                    message.push_str(&format!("; previous save kept as {id}"));
                }
                self.deps.hub.log(LogLevel::Info, message);
                if mine {
                    self.restore = None;
                }
                self.reload_snapshots();
            }
            Err(error) => {
                let error = format!("restore failed: {error}");
                if mine && let Some(dialog) = &mut self.restore {
                    // As before, the plan is gone: it may no longer hold.
                    dialog.restoring = false;
                    dialog.plan = None;
                    dialog.confirmed = false;
                    dialog.error = Some(error.clone());
                }
                self.log_error(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::types::{RestoreAction, RestoreFile, SnapshotIntegrity, SnapshotSummary};

    const ID: &str = "ds3/20000101T000000.000Z";

    fn key(allow_while_running: bool) -> PlanKey {
        PlanKey {
            game: "ds3".into(),
            snapshot: ID.into(),
            allow_while_running,
        }
    }

    fn plan(warnings: Vec<RestorePlanWarning>) -> RestorePlanResult {
        let blocking_warnings = warnings
            .iter()
            .copied()
            .filter(|warning| warning.blocks_restore_execution())
            .collect();
        RestorePlanResult {
            target_game_slug: "ds3".into(),
            snapshot: SnapshotSummary {
                id: ID.into(),
                dir: String::new(),
                game_slug: "ds3".into(),
                created_at: None,
                kind: None,
                label: None,
                folder: None,
                steam_id64: None,
                file_count: None,
                archive_size: None,
                integrity: SnapshotIntegrity::Verified,
                warnings: Vec::new(),
                attempts: 0,
                location: None,
            },
            restore_destination_path: Some("/saves".into()),
            target_exists: true,
            files_to_restore: vec![RestoreFile {
                path: "DS30000.sl2".into(),
                size: 1,
                action: RestoreAction::Overwrite,
            }],
            skipped_files: Vec::new(),
            safety_backup_planned: true,
            resolved_candidates: Vec::new(),
            warnings,
            blocking_warnings,
            activity_warnings: Vec::new(),
        }
    }

    fn frame(
        ctx: &egui::Context,
        dialog: &mut RestoreDialog,
        events: Vec<egui::Event>,
    ) -> Option<RestoreResponse> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut response = None;
        let mut output = ctx.run_ui(input, |ui| {
            response = dialog.show(ui.ctx(), false).or(response.take())
        });
        output.textures_delta.clear();
        response
    }

    fn key_press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn only_the_plan_asked_for_last_is_shown() {
        let mut dialog = RestoreDialog::new(key(false), 1, "Quicksave".into());
        dialog.replan(key(true), 2);
        // The first plan was for the old key and request.
        assert!(!dialog.finish_plan(&key(false), 1, Ok(plan(Vec::new()))));
        assert!(dialog.plan.is_none());
        // Same key, older request: a plan made before an account change.
        assert!(!dialog.finish_plan(&key(true), 1, Ok(plan(Vec::new()))));
        assert!(dialog.plan.is_none());
        assert!(dialog.finish_plan(&key(true), 2, Ok(plan(Vec::new()))));
        assert!(dialog.plan.is_some());
        assert!(!dialog.confirmed);
    }

    #[test]
    fn enter_never_confirms_and_escape_cancels() {
        let ctx = egui::Context::default();
        let mut dialog = RestoreDialog::new(key(false), 1, "Quicksave".into());
        dialog.finish_plan(&key(false), 1, Ok(plan(Vec::new())));
        dialog.confirmed = true;
        for _ in 0..2 {
            frame(&ctx, &mut dialog, vec![]);
        }
        // Even with the Restore button focused.
        ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::Next));
        for _ in 0..4 {
            assert_eq!(
                frame(
                    &ctx,
                    &mut dialog,
                    vec![key_press(egui::Key::Tab), key_press(egui::Key::Enter)]
                ),
                None
            );
        }
        assert_eq!(
            frame(&ctx, &mut dialog, vec![key_press(egui::Key::Escape)]),
            Some(RestoreResponse::Close)
        );
    }

    #[test]
    fn escape_does_not_close_while_restoring() {
        let ctx = egui::Context::default();
        let mut dialog = RestoreDialog::new(key(false), 1, "Quicksave".into());
        dialog.finish_plan(&key(false), 1, Ok(plan(Vec::new())));
        dialog.restoring = true;
        frame(&ctx, &mut dialog, vec![]);
        assert_eq!(
            frame(&ctx, &mut dialog, vec![key_press(egui::Key::Escape)]),
            None
        );
    }
}
