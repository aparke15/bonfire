//! Transient bottom-right toasts with optional Undo (8 s, Ctrl+Z) and
//! persistent error toasts.

use super::{
    SaveUiApp,
    format::{short_id, short_snapshot_name, snapshot_name},
    settings::SettingsForm,
    snapshot_menu::WAIT,
};
use crate::{
    hub::LogLevel,
    jobs::{Job, Organize, Outcome},
    theme,
};
use chrono::{Local, NaiveDate};
use eframe::egui::{
    self, Align2, CornerRadius, Frame, Margin, Order, RichText, Shadow, Stroke, vec2,
};
use savecore::{
    snapshot::SnapshotKind,
    types::{QuickSelection, QuickSlotsResult, SnapshotSummary},
};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

/// How long an informational toast without Undo stays on screen.
pub(super) const INFO_DURATION: Duration = Duration::from_secs(4);
/// How long a toast with Undo stays on screen (and accepts Ctrl+Z).
pub(super) const UNDO_DURATION: Duration = Duration::from_secs(8);
const MAX_TOASTS: usize = 5;
const MAX_WIDTH: f32 = 380.0;
const EDGE_MARGIN: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastKind {
    Info,
    Error,
}

/// What a toast's Undo button (or Ctrl+Z) reverts.
///
/// Future actions (such as Remove folder) can add variants here and a branch in [`SaveUiApp::run_undo`] without changing the
/// toast queue or UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UndoAction {
    /// Restore deleted snapshot(s) from Trash, and (if one was the quick
    /// slot) select it as the quick slot once restored.
    Delete {
        game: String,
        ids: Vec<String>,
        quick_slot: Option<String>,
    },
    /// Move snapshot(s) back to their previous folders.
    Move {
        game: String,
        /// `(snapshot_id, previous_folder)`.
        previous: Vec<(String, Option<String>)>,
    },
    /// Restore snapshot(s) to their previous labels.
    Rename {
        game: String,
        /// `(snapshot_id, previous_label)`.
        previous: Vec<(String, Option<String>)>,
    },
    /// Restore a snapshot's attempt count after resetting it.
    ResetAttempts {
        game: String,
        id: String,
        previous: u32,
    },
    /// Set each snapshot's location back to what it was.
    SetLocation {
        game: String,
        /// `(snapshot_id, previous_location)`.
        previous: Vec<(String, Option<String>)>,
    },
    /// Rename location `from` back to `to`.
    RenameLocation {
        game: String,
        from: String,
        to: String,
    },
}

/// A toast message paired with its optional Undo payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToastSpec {
    pub message: String,
    pub undo: Option<UndoAction>,
}

#[derive(Debug, Clone)]
pub(super) struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub undo: Option<UndoAction>,
    pub expires_at: Option<Instant>,
    show_snapshot: Option<String>,
    /// Hub error sequence ID when this toast mirrors `ActivityLog::pending_error`.
    pub hub_error_id: Option<u64>,
}

/// What the user triggered in the toast area this frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ToastOutcome {
    pub undo: Option<UndoAction>,
    pub dismissed_hub_errors: Vec<u64>,
    show_snapshot: Option<String>,
}

/// The toast queue: pure expiry, Undo window, error persistence, and foreground
/// drawing.
#[derive(Debug, Default)]
pub(super) struct ToastQueue {
    items: Vec<Toast>,
    next_id: u64,
}

impl ToastQueue {
    pub(super) fn push_info(&mut self, message: impl Into<String>, now: Instant) -> u64 {
        self.push(
            ToastKind::Info,
            message.into(),
            None,
            Some(now + INFO_DURATION),
            None,
            None,
        )
    }

    pub(super) fn push_undo(&mut self, spec: ToastSpec, now: Instant) -> u64 {
        let duration = if spec.undo.is_some() {
            UNDO_DURATION
        } else {
            INFO_DURATION
        };
        self.push(
            ToastKind::Info,
            spec.message,
            spec.undo,
            Some(now + duration),
            None,
            None,
        )
    }

    pub(super) fn push_error(
        &mut self,
        message: impl Into<String>,
        hub_error_id: Option<u64>,
    ) -> u64 {
        self.push(
            ToastKind::Error,
            message.into(),
            None,
            None,
            hub_error_id,
            None,
        )
    }

    fn push_show_snapshot(&mut self, id: String, now: Instant) {
        self.push(
            ToastKind::Info,
            "Snapshot created".into(),
            None,
            Some(now + UNDO_DURATION),
            None,
            Some(id),
        );
    }

    fn push(
        &mut self,
        kind: ToastKind,
        message: String,
        undo: Option<UndoAction>,
        expires_at: Option<Instant>,
        hub_error_id: Option<u64>,
        show_snapshot: Option<String>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Toast {
            id,
            kind,
            message,
            undo,
            expires_at,
            show_snapshot,
            hub_error_id,
        });
        self.enforce_limit();
        id
    }

    fn enforce_limit(&mut self) {
        while self.items.len() > MAX_TOASTS {
            let drop = self
                .items
                .iter()
                .position(|toast| toast.kind != ToastKind::Error)
                .unwrap_or(0);
            self.items.remove(drop);
        }
    }

    /// Removes expired toasts. Error toasts have no expiry and always stay.
    pub(super) fn prune(&mut self, now: Instant) -> bool {
        let before = self.items.len();
        self.items
            .retain(|toast| toast.expires_at.is_none_or(|at| now < at));
        self.items.len() != before
    }

    /// Time until the next toast expires, or `None` when no toast will expire
    /// on its own (empty queue or only error toasts).
    pub(super) fn next_expiry(&self, now: Instant) -> Option<Duration> {
        self.items
            .iter()
            .filter_map(|toast| toast.expires_at)
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    pub(super) fn dismiss(&mut self, id: u64) -> Option<Toast> {
        let index = self.items.iter().position(|toast| toast.id == id)?;
        Some(self.items.remove(index))
    }

    pub(super) fn has_undo(&self, now: Instant) -> bool {
        self.items
            .iter()
            .any(|toast| toast.undo.is_some() && toast.expires_at.is_none_or(|at| now < at))
    }

    pub(super) fn take_undo(&mut self, id: u64, now: Instant) -> Option<UndoAction> {
        self.prune(now);
        let index = self
            .items
            .iter()
            .position(|toast| toast.id == id && toast.undo.is_some())?;
        self.items.remove(index).undo
    }

    /// Consumes the newest visible toast that carries an Undo action.
    pub(super) fn take_latest_undo(&mut self, now: Instant) -> Option<UndoAction> {
        self.prune(now);
        let index = self.items.iter().rposition(|toast| toast.undo.is_some())?;
        self.items.remove(index).undo
    }

    #[cfg(test)]
    pub(super) fn items(&self) -> &[Toast] {
        &self.items
    }

    /// Draws the bottom-right foreground toast area, handles Ctrl+Z and button
    /// clicks, and schedules a repaint for the next expiry without busy-looping.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        bottom_inset: f32,
        shortcuts_allowed: bool,
        writing: bool,
    ) -> ToastOutcome {
        let mut outcome = ToastOutcome::default();
        self.prune(now);

        if shortcuts_allowed
            && !writing
            && self.has_undo(now)
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z))
        {
            outcome.undo = self.take_latest_undo(now);
        }

        if self.items.is_empty() {
            return outcome;
        }

        let tokens = theme::tokens(ctx);
        let max_width = (ctx.content_rect().width() - EDGE_MARGIN * 2.0).clamp(180.0, MAX_WIDTH);
        let show_enabled = ctx.memory(|mem| mem.top_modal_layer().is_none());
        let mut undo_clicked = None;
        let mut show_clicked = None;
        let mut dismiss_clicked = None;

        egui::Area::new(egui::Id::unique("toasts"))
            .order(Order::Foreground)
            .interactable(true)
            .movable(false)
            .anchor(
                Align2::RIGHT_BOTTOM,
                vec2(-EDGE_MARGIN, -(bottom_inset + EDGE_MARGIN)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for toast in &self.items {
                    let is_error = toast.kind == ToastKind::Error;
                    let stroke = if is_error {
                        Stroke::new(1.5, tokens.bad)
                    } else {
                        Stroke::new(1.0, tokens.line)
                    };
                    let text_color = if is_error { tokens.bad } else { tokens.ink };
                    Frame::new()
                        .fill(tokens.surfaces.panel)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 8))
                        .shadow(Shadow {
                            offset: [0, 2],
                            blur: 8,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(64),
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let reserve = match (
                                    is_error,
                                    toast.undo.is_some(),
                                    toast.show_snapshot.is_some(),
                                ) {
                                    (true, _, _) => 72.0,
                                    (_, true, _) => 84.0,
                                    (_, _, true) => 128.0,
                                    _ => 28.0,
                                };
                                ui.scope(|ui| {
                                    ui.set_max_width((max_width - reserve).max(100.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&toast.message).color(text_color),
                                        )
                                        .wrap(),
                                    );
                                });
                                if toast.undo.is_some() {
                                    let button =
                                        ui.add_enabled(!writing, egui::Button::new("Undo").small());
                                    let response = if writing {
                                        button.on_disabled_hover_text(WAIT)
                                    } else {
                                        button.on_hover_text("Undo (Ctrl+Z)")
                                    };
                                    if response.clicked() {
                                        undo_clicked = Some(toast.id);
                                    }
                                }
                                if toast.show_snapshot.is_some()
                                    && ui
                                        .add_enabled(
                                            show_enabled,
                                            egui::Button::new("Show snapshot").small(),
                                        )
                                        .clicked()
                                {
                                    show_clicked = Some(toast.id);
                                }
                                let dismiss_label = if is_error { "Dismiss" } else { "✕" };
                                if ui
                                    .small_button(dismiss_label)
                                    .on_hover_text("Dismiss")
                                    .clicked()
                                {
                                    dismiss_clicked = Some(toast.id);
                                }
                            });
                        });
                }
            });

        if let Some(id) = undo_clicked
            && outcome.undo.is_none()
        {
            outcome.undo = self.take_undo(id, now);
        }
        if let Some(id) = show_clicked {
            outcome.show_snapshot = self.dismiss(id).and_then(|toast| toast.show_snapshot);
        }
        if let Some(id) = dismiss_clicked
            && let Some(toast) = self.dismiss(id)
            && let Some(hub_id) = toast.hub_error_id
        {
            outcome.dismissed_hub_errors.push(hub_id);
        }

        if outcome.undo.is_some()
            || outcome.show_snapshot.is_some()
            || !outcome.dismissed_hub_errors.is_empty()
            || dismiss_clicked.is_some()
        {
            ctx.request_repaint();
        }
        if let Some(wait) = self.next_expiry(now) {
            ctx.request_repaint_after(wait);
        }
        outcome
    }
}

/// Builds the toast and Undo payload for moving one or more snapshots to the
/// Trash, naming the fallback quick slot (or that none is left) when the quick
/// slot itself was deleted.
pub(super) fn build_delete_toast(
    game: &str,
    ids: Vec<String>,
    deleted_quick_slot: Option<String>,
    quick_after: Option<&QuickSlotsResult>,
    snapshots: &[SnapshotSummary],
    today: NaiveDate,
) -> ToastSpec {
    let base = match ids.len() {
        1 => "Moved to Trash".to_owned(),
        n => format!("Moved {n} snapshots to Trash"),
    };
    let message = if deleted_quick_slot.is_some() {
        let fallback = quick_after.and_then(|quick| {
            let current = quick.current.as_deref()?;
            quick
                .quicksaves
                .iter()
                .find(|snapshot| snapshot.id == current)
                .or_else(|| snapshots.iter().find(|snapshot| snapshot.id == current))
                .map(|snapshot| short_snapshot_name(snapshot, today))
                .or_else(|| Some(short_id(current).to_owned()))
        });
        match fallback {
            Some(name) => format!("{base}. Quickload now restores {name}"),
            None => format!("{base}. No quick slot left"),
        }
    } else {
        base
    };
    ToastSpec {
        message,
        undo: Some(UndoAction::Delete {
            game: game.to_owned(),
            ids,
            quick_slot: deleted_quick_slot,
        }),
    }
}

/// Builds the toast and Undo payload for moving one or more snapshots to
/// `target_folder` (`None` = Unfiled).
pub(super) fn build_move_toast(
    game: &str,
    previous: Vec<(String, Option<String>)>,
    target_folder: Option<&str>,
) -> ToastSpec {
    let destination = target_folder.unwrap_or("Unfiled");
    let message = match previous.len() {
        1 => format!("Moved to {destination}"),
        n => format!("Moved {n} snapshots to {destination}"),
    };
    ToastSpec {
        message,
        undo: Some(UndoAction::Move {
            game: game.to_owned(),
            previous,
        }),
    }
}

/// Toast copy after undoing a Move.
pub(super) fn build_move_back_message(
    count: usize,
    uniform_folder: Option<Option<&str>>,
) -> String {
    match (count, uniform_folder) {
        (1, Some(Some(folder))) => format!("Moved back to {folder}"),
        (1, Some(None)) => "Moved back to Unfiled".to_owned(),
        (n, Some(Some(folder))) => format!("Moved {n} snapshots back to {folder}"),
        (n, Some(None)) => format!("Moved {n} snapshots back to Unfiled"),
        (n, None) => format!("Moved {n} snapshots back"),
    }
}

/// Builds the toast and Undo payload for renaming (labelling or clearing the
/// label on) one or more snapshots.
pub(super) fn build_rename_toast(
    game: &str,
    previous: Vec<(String, Option<String>)>,
    new_label: Option<&str>,
    retention_hint: bool,
) -> ToastSpec {
    let trimmed = new_label.map(str::trim).filter(|label| !label.is_empty());
    let mut message = match trimmed {
        Some(label) => format!("Renamed to \"{label}\""),
        None => "Cleared label".to_owned(),
    };
    if retention_hint && trimmed.is_some() {
        message.push_str(". Labelled snapshots are kept until you delete them.");
    }
    ToastSpec {
        message,
        undo: Some(UndoAction::Rename {
            game: game.to_owned(),
            previous,
        }),
    }
}

/// Builds the toast and Undo payload for resetting a snapshot's attempt count.
pub(super) fn build_reset_attempts_toast(game: &str, id: &str, previous: u32) -> ToastSpec {
    ToastSpec {
        message: "Reset attempts".to_owned(),
        undo: Some(UndoAction::ResetAttempts {
            game: game.to_owned(),
            id: id.to_owned(),
            previous,
        }),
    }
}

/// Builds the toast and Undo payload for setting (or, with `None`, clearing)
/// the location of the snapshots in `previous`.
pub(super) fn build_set_location_toast(
    game: &str,
    previous: Vec<(String, Option<String>)>,
    location: Option<&str>,
) -> ToastSpec {
    let message = match (previous.len(), location) {
        (1, Some(location)) => format!("Location set to \"{location}\""),
        (n, Some(location)) => format!("Set the location of {n} snapshots to \"{location}\""),
        (1, None) => "Cleared the location".to_owned(),
        (n, None) => format!("Cleared the location of {n} snapshots"),
    };
    ToastSpec {
        message,
        undo: Some(UndoAction::SetLocation {
            game: game.to_owned(),
            previous,
        }),
    }
}

/// Builds the toast and Undo payload for renaming location `from` to `to`.
/// A merge into another location is undone by setting the snapshots that
/// were at `from` back (`merged`), not by renaming back, which would take the
/// other location's snapshots too.
pub(super) fn build_rename_location_toast(
    game: &str,
    from: &str,
    to: &str,
    merged: Option<Vec<(String, Option<String>)>>,
) -> ToastSpec {
    match merged {
        Some(previous) => ToastSpec {
            message: format!("Merged \"{from}\" into \"{to}\""),
            // Only trashed snapshots were there: nothing Undo could set back.
            undo: (!previous.is_empty()).then(|| UndoAction::SetLocation {
                game: game.to_owned(),
                previous,
            }),
        },
        None => ToastSpec {
            message: format!("Renamed the location to \"{to}\""),
            undo: Some(UndoAction::RenameLocation {
                game: game.to_owned(),
                from: to.to_owned(),
                to: from.to_owned(),
            }),
        },
    }
}

#[derive(Debug, Clone)]
pub(super) struct PendingRename {
    pub game: String,
    pub old_label: Option<String>,
    pub kind: Option<SnapshotKind>,
    pub is_undo: bool,
}

#[derive(Debug, Clone)]
pub(super) struct PendingAttemptsReset {
    pub game: String,
    pub old_attempts: u32,
    pub is_undo: bool,
}

#[derive(Debug, Clone)]
struct PendingQuickUndo {
    game: String,
    snapshot_id: String,
    restored_count: usize,
    restored_name: Option<String>,
}

/// Toast queue plus the lightweight prior-state tracking needed to construct
/// Undo payloads when background jobs finish. Kept as one field on `SaveUiApp`.
#[derive(Debug, Default)]
pub(super) struct Toasts {
    queue: ToastQueue,
    bottom_inset: f32,
    seen_hub_error: u64,
    shown_label_retention_hint: bool,
    pending_moves: HashMap<String, VecDeque<Option<String>>>,
    pending_renames: HashMap<String, VecDeque<PendingRename>>,
    pending_attempts: HashMap<String, VecDeque<PendingAttemptsReset>>,
    pending_quick_undo: Option<PendingQuickUndo>,
}

impl Toasts {
    pub(super) fn set_bottom_inset(&mut self, inset: f32) {
        self.bottom_inset = inset.max(0.0);
    }

    pub(super) fn push_info(&mut self, message: impl Into<String>) {
        self.queue.push_info(message, Instant::now());
    }

    pub(super) fn push_undo(&mut self, spec: ToastSpec) {
        self.queue.push_undo(spec, Instant::now());
    }

    pub(super) fn push_show_snapshot(&mut self, id: String) {
        self.queue.push_show_snapshot(id, Instant::now());
    }

    pub(super) fn sync_hub_error(&mut self, error: Option<(u64, String)>) {
        if let Some((id, message)) = error
            && id > self.seen_hub_error
        {
            self.seen_hub_error = id;
            self.queue.push_error(message, Some(id));
        }
    }

    pub(super) fn remember_move(&mut self, id: &str, old_folder: Option<String>) {
        self.pending_moves
            .entry(id.to_owned())
            .or_default()
            .push_back(old_folder);
    }

    pub(super) fn take_pending_moves(&mut self, ids: &[String]) -> Vec<(String, Option<String>)> {
        ids.iter()
            .map(|id| {
                let old = self
                    .pending_moves
                    .get_mut(id)
                    .and_then(VecDeque::pop_front)
                    .flatten();
                if self.pending_moves.get(id).is_some_and(VecDeque::is_empty) {
                    self.pending_moves.remove(id);
                }
                (id.clone(), old)
            })
            .collect()
    }

    pub(super) fn discard_pending_move(&mut self, id: &str) {
        if let Some(queue) = self.pending_moves.get_mut(id) {
            queue.pop_front();
            if queue.is_empty() {
                self.pending_moves.remove(id);
            }
        }
    }

    pub(super) fn remember_rename(
        &mut self,
        game: &str,
        id: &str,
        old_label: Option<String>,
        kind: Option<SnapshotKind>,
    ) {
        self.pending_renames
            .entry(id.to_owned())
            .or_default()
            .push_back(PendingRename {
                game: game.to_owned(),
                old_label,
                kind,
                is_undo: false,
            });
    }

    pub(super) fn remember_undo_rename(&mut self, game: &str, id: &str) {
        self.pending_renames
            .entry(id.to_owned())
            .or_default()
            .push_back(PendingRename {
                game: game.to_owned(),
                old_label: None,
                kind: None,
                is_undo: true,
            });
    }

    pub(super) fn take_pending_rename(&mut self, id: &str) -> Option<PendingRename> {
        let entry = self
            .pending_renames
            .get_mut(id)
            .and_then(VecDeque::pop_front);
        if self.pending_renames.get(id).is_some_and(VecDeque::is_empty) {
            self.pending_renames.remove(id);
        }
        entry
    }

    pub(super) fn remember_reset_attempts(&mut self, game: &str, id: &str, old_attempts: u32) {
        self.pending_attempts
            .entry(id.to_owned())
            .or_default()
            .push_back(PendingAttemptsReset {
                game: game.to_owned(),
                old_attempts,
                is_undo: false,
            });
    }

    pub(super) fn remember_undo_attempts(&mut self, game: &str, id: &str) {
        self.pending_attempts
            .entry(id.to_owned())
            .or_default()
            .push_back(PendingAttemptsReset {
                game: game.to_owned(),
                old_attempts: 0,
                is_undo: true,
            });
    }

    pub(super) fn take_pending_attempts(&mut self, id: &str) -> Option<PendingAttemptsReset> {
        let entry = self
            .pending_attempts
            .get_mut(id)
            .and_then(VecDeque::pop_front);
        if self
            .pending_attempts
            .get(id)
            .is_some_and(VecDeque::is_empty)
        {
            self.pending_attempts.remove(id);
        }
        entry
    }

    /// Returns `true` at most once per session when labelling a quick, auto or
    /// safety snapshot, so the toast can explain that labelled snapshots are kept.
    pub(super) fn take_label_retention_hint(&mut self, kind: Option<SnapshotKind>) -> bool {
        if !self.shown_label_retention_hint
            && matches!(
                kind,
                Some(SnapshotKind::Quick | SnapshotKind::Auto | SnapshotKind::Safety)
            )
        {
            self.shown_label_retention_hint = true;
            true
        } else {
            false
        }
    }

    pub(super) fn expect_quick_slot_restore(
        &mut self,
        game: &str,
        snapshot_id: &str,
        restored_count: usize,
        restored_name: Option<String>,
    ) {
        self.pending_quick_undo = Some(PendingQuickUndo {
            game: game.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
            restored_count,
            restored_name,
        });
    }

    fn take_quick_slot_restore(
        &mut self,
        game: &str,
        selection: &QuickSelection,
    ) -> Option<PendingQuickUndo> {
        let matches = self.pending_quick_undo.as_ref().is_some_and(|pending| {
            pending.game == game
                && matches!(selection, QuickSelection::Snapshot(id) if *id == pending.snapshot_id)
        });
        if matches {
            self.pending_quick_undo.take()
        } else {
            None
        }
    }
}

impl SaveUiApp {
    pub(super) fn sync_hub_error(&mut self) {
        let error = self
            .deps
            .hub
            .state
            .lock()
            .unwrap()
            .log
            .pending_error
            .clone();
        self.toasts.sync_hub_error(error);
    }

    pub(super) fn remember_move(&mut self, id: &str) {
        let old_folder = self
            .snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .and_then(|snapshot| snapshot.folder.clone());
        self.toasts.remember_move(id, old_folder);
    }

    pub(super) fn remember_rename(&mut self, game: &str, id: &str) {
        let snapshot = self.snapshots.iter().find(|snapshot| snapshot.id == id);
        let old_label = snapshot.and_then(|snapshot| snapshot.label.clone());
        let kind = snapshot.and_then(|snapshot| snapshot.kind);
        self.toasts.remember_rename(game, id, old_label, kind);
    }

    pub(super) fn remember_reset_attempts(&mut self, game: &str, id: &str) {
        let old_attempts = self
            .snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .map(|snapshot| snapshot.attempts)
            .or_else(|| {
                self.quick
                    .as_ref()
                    .and_then(|quick| quick.quicksaves.iter().find(|s| s.id == id))
                    .map(|snapshot| snapshot.attempts)
            })
            .unwrap_or(0);
        self.toasts.remember_reset_attempts(game, id, old_attempts);
    }

    pub(super) fn show_toasts(&mut self, ctx: &egui::Context) {
        let recording_hotkey = self
            .settings_form
            .as_ref()
            .is_some_and(SettingsForm::is_recording);
        let shortcuts_allowed = !self.modal_open()
            && !recording_hotkey
            && !self.theme_settings.building()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx);
        let writing = self.jobs.writing() || self.deps.hub.state.lock().unwrap().busy;
        let outcome = self.toasts.queue.show(
            ctx,
            Instant::now(),
            self.toasts.bottom_inset,
            shortcuts_allowed,
            writing,
        );
        if !outcome.dismissed_hub_errors.is_empty() {
            let mut state = self.deps.hub.state.lock().unwrap();
            for id in outcome.dismissed_hub_errors {
                state.log.dismiss_error(id);
            }
        }
        if let Some(undo) = outcome.undo {
            self.run_undo(undo);
        }
        if let Some(id) = outcome.show_snapshot {
            self.show_backed_up_snapshot(id);
        }
    }

    pub(super) fn run_undo(&mut self, undo: UndoAction) {
        match undo {
            UndoAction::Delete {
                game,
                ids,
                quick_slot,
            } => {
                self.jobs.spawn(Job::Organize {
                    game,
                    action: Organize::RestoreFromTrash {
                        ids,
                        restore_quick_slot: quick_slot,
                    },
                });
            }
            UndoAction::Move { game, previous } => {
                self.jobs.spawn(Job::Organize {
                    game,
                    action: Organize::MoveMany { moves: previous },
                });
            }
            UndoAction::Rename { game, previous } => {
                for (id, old_label) in previous {
                    self.toasts.remember_undo_rename(&game, &id);
                    self.jobs.spawn(Job::Label {
                        id,
                        label: old_label.unwrap_or_default(),
                    });
                }
            }
            UndoAction::ResetAttempts { game, id, previous } => {
                self.toasts.remember_undo_attempts(&game, &id);
                self.jobs.spawn(Job::SetAttempts {
                    id,
                    attempts: previous,
                });
            }
            UndoAction::SetLocation { game, previous } => {
                self.jobs.spawn(Job::Organize {
                    game,
                    action: Organize::SetLocation {
                        changes: previous,
                        previous: Vec::new(),
                    },
                });
            }
            UndoAction::RenameLocation { game, from, to } => {
                self.jobs.spawn(Job::Organize {
                    game,
                    action: Organize::RenameLocation {
                        from,
                        to,
                        undo: true,
                    },
                });
            }
        }
    }

    pub(super) fn finish_label(&mut self, id: &str, result: Outcome<SnapshotSummary>) {
        let pending = self.toasts.take_pending_rename(id);
        match result {
            Ok(summary) => {
                self.deps
                    .hub
                    .log(LogLevel::Info, format!("Label saved for {id}"));
                if self.selected_snapshot.as_deref() == Some(id) {
                    self.label_edit = summary.label.clone().unwrap_or_default();
                    if let Some(details) = &mut self.details {
                        details.snapshot.label = summary.label.clone();
                    }
                }
                match pending {
                    Some(PendingRename { is_undo: true, .. }) => {
                        let message = match summary.label.as_deref() {
                            Some(label) => format!("Restored label \"{label}\""),
                            None => "Cleared label".to_owned(),
                        };
                        self.toasts.push_info(message);
                    }
                    Some(PendingRename {
                        game,
                        old_label,
                        kind,
                        is_undo: false,
                    }) if summary.label != old_label => {
                        let retention_hint =
                            summary.label.is_some() && self.toasts.take_label_retention_hint(kind);
                        let spec = build_rename_toast(
                            &game,
                            vec![(id.to_owned(), old_label)],
                            summary.label.as_deref(),
                            retention_hint,
                        );
                        self.toasts.push_undo(spec);
                    }
                    _ => {}
                }
                self.reload_snapshots();
            }
            Err(error) => self.log_error(error),
        }
    }

    pub(super) fn finish_set_attempts(&mut self, id: &str, result: Outcome<SnapshotSummary>) {
        let pending = self.toasts.take_pending_attempts(id);
        match result {
            Ok(summary) => {
                let message = if summary.attempts == 0 {
                    format!("Reset attempts for {id}")
                } else {
                    format!("Set attempts for {id} to {}", summary.attempts)
                };
                self.deps.hub.log(LogLevel::Info, message);
                self.apply_attempts_update(id, summary.attempts);
                match pending {
                    Some(PendingAttemptsReset { is_undo: true, .. }) => {
                        let unit = if summary.attempts == 1 {
                            "attempt"
                        } else {
                            "attempts"
                        };
                        self.toasts
                            .push_info(format!("Restored {} {unit}", summary.attempts));
                    }
                    Some(PendingAttemptsReset {
                        game,
                        old_attempts,
                        is_undo: false,
                    }) if summary.attempts != old_attempts => {
                        let spec = build_reset_attempts_toast(&game, id, old_attempts);
                        self.toasts.push_undo(spec);
                    }
                    _ => {}
                }
                self.reload_snapshots();
            }
            Err(error) => self.log_error(error),
        }
    }

    pub(super) fn finish_select_quick(
        &mut self,
        game: &str,
        selection: &QuickSelection,
        result: Outcome<QuickSlotsResult>,
    ) {
        self.quick_change.finish(game, selection);
        let quick_undo = self.toasts.take_quick_slot_restore(game, selection);
        match result {
            Ok(quick) => {
                let today = Local::now().date_naive();
                let same_game = self.selected_game.as_deref() == Some(game);
                let summary = quick.current.as_deref().and_then(|id| {
                    quick
                        .quicksaves
                        .iter()
                        .find(|snapshot| snapshot.id == id)
                        .or_else(|| {
                            same_game
                                .then(|| self.snapshots.iter().find(|snapshot| snapshot.id == id))
                                .flatten()
                        })
                });
                let logged = quick.current.as_deref().map(|id| {
                    summary
                        .map(snapshot_name)
                        .or_else(|| {
                            quick_undo
                                .as_ref()
                                .and_then(|pending| pending.restored_name.clone())
                        })
                        .unwrap_or_else(|| id.to_owned())
                });
                let restores = quick.current.as_deref().map(|id| {
                    summary
                        .map(|snapshot| short_snapshot_name(snapshot, today))
                        .or_else(|| {
                            quick_undo
                                .as_ref()
                                .and_then(|pending| pending.restored_name.clone())
                        })
                        .unwrap_or_else(|| short_id(id).to_owned())
                });
                if let Some(logged) = logged {
                    self.deps
                        .hub
                        .log(LogLevel::Info, format!("Quickload now restores {logged}"));
                }
                if let Some(restores) = restores {
                    let message = match quick_undo {
                        Some(PendingQuickUndo {
                            restored_count: 1, ..
                        }) => format!("Restored from Trash. Quickload now restores {restores}"),
                        Some(PendingQuickUndo { restored_count, .. }) => format!(
                            "Restored {restored_count} snapshots from Trash. Quickload now restores {restores}"
                        ),
                        None => format!("Quickload now restores {restores}"),
                    };
                    self.toasts.push_info(message);
                }
                if same_game {
                    self.quick = Some(quick);
                }
            }
            Err(error) => self.log_error(format!("couldn't change the quick slot: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use savecore::types::SnapshotIntegrity;

    fn snapshot(
        id: &str,
        kind: SnapshotKind,
        label: Option<&str>,
        created_at: Option<&str>,
    ) -> SnapshotSummary {
        SnapshotSummary {
            id: id.into(),
            dir: String::new(),
            game_slug: "er".into(),
            created_at: created_at.map(str::to_owned),
            kind: Some(kind),
            label: label.map(str::to_owned),
            folder: None,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
            attempts: 0,
            location: None,
        }
    }

    fn local_rfc3339(year: i32, month: u32, day: u32, hour: u32, min: u32) -> (String, NaiveDate) {
        let local = Local
            .with_ymd_and_hms(year, month, day, hour, min, 0)
            .single()
            .unwrap();
        (local.to_rfc3339(), local.date_naive())
    }

    #[test]
    fn info_toasts_expire_after_info_duration() {
        let t0 = Instant::now();
        let mut queue = ToastQueue::default();
        queue.push_info("Copied snapshot ID", t0);

        assert!(!queue.prune(t0 + INFO_DURATION - Duration::from_millis(1)));
        assert_eq!(queue.items().len(), 1);
        assert_eq!(
            queue.next_expiry(t0 + Duration::from_secs(1)),
            Some(INFO_DURATION - Duration::from_secs(1))
        );

        assert!(queue.prune(t0 + INFO_DURATION));
        assert!(queue.items().is_empty());
        assert_eq!(queue.next_expiry(t0 + INFO_DURATION), None);
    }

    #[test]
    fn undo_toasts_stay_for_eight_seconds_and_accept_undo_only_while_visible() {
        let t0 = Instant::now();
        let mut queue = ToastQueue::default();
        let undo = UndoAction::Delete {
            game: "er".into(),
            ids: vec!["er/a".into()],
            quick_slot: None,
        };
        let id = queue.push_undo(
            ToastSpec {
                message: "Moved to Trash".into(),
                undo: Some(undo.clone()),
            },
            t0,
        );

        assert!(queue.has_undo(t0 + Duration::from_secs(7)));
        assert_eq!(
            queue.next_expiry(t0 + Duration::from_secs(3)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            queue.take_undo(id, t0 + Duration::from_secs(7)),
            Some(undo.clone())
        );
        assert!(queue.items().is_empty());

        // Past the 8-second window, Undo expires and can no longer trigger.
        let id2 = queue.push_undo(
            ToastSpec {
                message: "Moved to Trash".into(),
                undo: Some(undo),
            },
            t0,
        );
        assert!(!queue.has_undo(t0 + UNDO_DURATION));
        assert_eq!(queue.take_undo(id2, t0 + UNDO_DURATION), None);
        assert_eq!(queue.take_latest_undo(t0 + UNDO_DURATION), None);
        assert!(queue.items().is_empty());
    }

    #[test]
    fn latest_undo_picks_the_most_recent_visible_undo_toast() {
        let t0 = Instant::now();
        let mut queue = ToastQueue::default();
        let first = UndoAction::Move {
            game: "er".into(),
            previous: vec![("er/1".into(), None)],
        };
        let second = UndoAction::Rename {
            game: "er".into(),
            previous: vec![("er/2".into(), Some("Old".into()))],
        };
        queue.push_undo(
            ToastSpec {
                message: "Moved to Bosses".into(),
                undo: Some(first.clone()),
            },
            t0,
        );
        queue.push_undo(
            ToastSpec {
                message: "Renamed to \"New\"".into(),
                undo: Some(second.clone()),
            },
            t0 + Duration::from_secs(1),
        );
        queue.push_info("Copied snapshot ID", t0 + Duration::from_secs(2));

        assert_eq!(
            queue.take_latest_undo(t0 + Duration::from_secs(3)),
            Some(second)
        );
        assert_eq!(
            queue.take_latest_undo(t0 + Duration::from_secs(3)),
            Some(first)
        );
        assert_eq!(queue.take_latest_undo(t0 + Duration::from_secs(3)), None);
        // Plain info toast remains untouched.
        assert_eq!(queue.items().len(), 1);
    }

    #[test]
    fn error_toasts_stay_until_dismissed_and_schedule_no_repaint() {
        let t0 = Instant::now();
        let mut queue = ToastQueue::default();
        let err_id = queue.push_error("backup failed: disk full", Some(42));

        assert!(!queue.prune(t0 + Duration::from_secs(3600)));
        assert_eq!(queue.items().len(), 1);
        assert_eq!(queue.next_expiry(t0), None);

        // Info toasts drop before error toasts when hitting the queue cap.
        for i in 0..MAX_TOASTS + 2 {
            queue.push_info(format!("info {i}"), t0);
        }
        assert!(queue.items().iter().any(|toast| toast.id == err_id));

        let dismissed = queue.dismiss(err_id).unwrap();
        assert_eq!(dismissed.hub_error_id, Some(42));
        assert!(queue.items().iter().all(|toast| toast.id != err_id));
    }

    #[test]
    fn delete_toast_covers_single_multi_and_quick_slot_fallback() {
        let (at, today) = local_rfc3339(2026, 12, 13, 14, 32);
        let fallback_quick = snapshot("er/q1", SnapshotKind::Quick, None, Some(&at));
        let labelled_fallback = snapshot(
            "er/q2",
            SnapshotKind::Quick,
            Some("Before Margit"),
            Some(&at),
        );

        // Single delete, not the quick slot.
        let single = build_delete_toast("er", vec!["er/a".into()], None, None, &[], today);
        assert_eq!(single.message, "Moved to Trash");
        assert_eq!(
            single.undo,
            Some(UndoAction::Delete {
                game: "er".into(),
                ids: vec!["er/a".into()],
                quick_slot: None,
            })
        );

        // Multi-delete, not the quick slot: one toast, one Undo with all IDs.
        let multi = build_delete_toast(
            "er",
            vec!["er/a".into(), "er/b".into(), "er/c".into(), "er/d".into()],
            None,
            None,
            &[],
            today,
        );
        assert_eq!(multi.message, "Moved 4 snapshots to Trash");
        assert_eq!(
            multi.undo,
            Some(UndoAction::Delete {
                game: "er".into(),
                ids: vec!["er/a".into(), "er/b".into(), "er/c".into(), "er/d".into()],
                quick_slot: None,
            })
        );

        // Deleting the quick slot with an unlabelled quicksave fallback.
        let quick_after = QuickSlotsResult {
            game_slug: "er".into(),
            current: Some("er/q1".into()),
            problem: None,
            quicksaves: vec![fallback_quick],
        };
        let deleted_quick = build_delete_toast(
            "er",
            vec!["er/q_deleted".into()],
            Some("er/q_deleted".into()),
            Some(&quick_after),
            &[],
            today,
        );
        assert_eq!(
            deleted_quick.message,
            "Moved to Trash. Quickload now restores Quicksave · 14:32"
        );
        assert_eq!(
            deleted_quick.undo,
            Some(UndoAction::Delete {
                game: "er".into(),
                ids: vec!["er/q_deleted".into()],
                quick_slot: Some("er/q_deleted".into()),
            })
        );

        // Deleting the quick slot with a labelled fallback.
        let labelled_after = QuickSlotsResult {
            game_slug: "er".into(),
            current: Some("er/q2".into()),
            problem: None,
            quicksaves: vec![labelled_fallback],
        };
        let deleted_labelled_fallback = build_delete_toast(
            "er",
            vec!["er/q_deleted".into()],
            Some("er/q_deleted".into()),
            Some(&labelled_after),
            &[],
            today,
        );
        assert_eq!(
            deleted_labelled_fallback.message,
            "Moved to Trash. Quickload now restores \"Before Margit\""
        );

        // Deleting the quick slot with no fallback left.
        let empty_after = QuickSlotsResult {
            game_slug: "er".into(),
            current: None,
            problem: None,
            quicksaves: Vec::new(),
        };
        let none_left = build_delete_toast(
            "er",
            vec!["er/q_deleted".into()],
            Some("er/q_deleted".into()),
            Some(&empty_after),
            &[],
            today,
        );
        assert_eq!(none_left.message, "Moved to Trash. No quick slot left");
        assert_eq!(
            none_left.undo,
            Some(UndoAction::Delete {
                game: "er".into(),
                ids: vec!["er/q_deleted".into()],
                quick_slot: Some("er/q_deleted".into()),
            })
        );

        // Multi-delete that includes the quick slot.
        let multi_quick = build_delete_toast(
            "er",
            vec!["er/1".into(), "er/q_deleted".into(), "er/3".into()],
            Some("er/q_deleted".into()),
            Some(&empty_after),
            &[],
            today,
        );
        assert_eq!(
            multi_quick.message,
            "Moved 3 snapshots to Trash. No quick slot left"
        );
        assert_eq!(
            multi_quick.undo,
            Some(UndoAction::Delete {
                game: "er".into(),
                ids: vec!["er/1".into(), "er/q_deleted".into(), "er/3".into()],
                quick_slot: Some("er/q_deleted".into()),
            })
        );
    }

    #[test]
    fn set_location_toast_records_each_snapshots_previous_location() {
        let previous = vec![
            ("er/1".to_owned(), Some("Stormhill".to_owned())),
            ("er/2".to_owned(), None),
        ];
        let single = build_set_location_toast("er", previous[..1].to_vec(), Some("Liurnia"));
        assert_eq!(single.message, "Location set to \"Liurnia\"");
        assert_eq!(
            single.undo,
            Some(UndoAction::SetLocation {
                game: "er".into(),
                previous: previous[..1].to_vec(),
            })
        );
        let multi = build_set_location_toast("er", previous.clone(), Some("Liurnia"));
        assert_eq!(
            multi.message,
            "Set the location of 2 snapshots to \"Liurnia\""
        );
        assert_eq!(
            multi.undo,
            Some(UndoAction::SetLocation {
                game: "er".into(),
                previous: previous.clone(),
            })
        );
        assert_eq!(
            build_set_location_toast("er", previous[..1].to_vec(), None).message,
            "Cleared the location"
        );
        assert_eq!(
            build_set_location_toast("er", previous, None).message,
            "Cleared the location of 2 snapshots"
        );
    }

    #[test]
    fn rename_location_toast_renames_back_or_sets_merged_snapshots_back() {
        let renamed = build_rename_location_toast("er", "Stormhill", "Limgrave", None);
        assert_eq!(renamed.message, "Renamed the location to \"Limgrave\"");
        assert_eq!(
            renamed.undo,
            Some(UndoAction::RenameLocation {
                game: "er".into(),
                from: "Limgrave".into(),
                to: "Stormhill".into(),
            })
        );

        let previous = vec![("er/1".to_owned(), Some("stormhill".to_owned()))];
        let merged =
            build_rename_location_toast("er", "Stormhill", "Limgrave", Some(previous.clone()));
        assert_eq!(merged.message, "Merged \"Stormhill\" into \"Limgrave\"");
        assert_eq!(
            merged.undo,
            Some(UndoAction::SetLocation {
                game: "er".into(),
                previous,
            })
        );

        // Only trashed snapshots were merged: nothing to set back.
        let trash_only = build_rename_location_toast("er", "Stormhill", "Limgrave", Some(vec![]));
        assert_eq!(trash_only.undo, None);
    }

    #[test]
    fn move_toast_records_each_snapshots_previous_folder() {
        let single = build_move_toast(
            "ds3",
            vec![("ds3/1".into(), Some("Bosses".into()))],
            Some("Any%"),
        );
        assert_eq!(single.message, "Moved to Any%");
        assert_eq!(
            single.undo,
            Some(UndoAction::Move {
                game: "ds3".into(),
                previous: vec![("ds3/1".into(), Some("Bosses".into()))],
            })
        );

        let unfiled = build_move_toast("ds3", vec![("ds3/1".into(), Some("Bosses".into()))], None);
        assert_eq!(unfiled.message, "Moved to Unfiled");

        let multi = build_move_toast(
            "ds3",
            vec![
                ("ds3/1".into(), Some("Bosses".into())),
                ("ds3/2".into(), None),
            ],
            Some("Any%"),
        );
        assert_eq!(multi.message, "Moved 2 snapshots to Any%");
        assert_eq!(
            multi.undo,
            Some(UndoAction::Move {
                game: "ds3".into(),
                previous: vec![
                    ("ds3/1".into(), Some("Bosses".into())),
                    ("ds3/2".into(), None),
                ],
            })
        );
    }

    #[test]
    fn rename_toast_records_previous_label_and_optional_retention_hint() {
        let renamed = build_rename_toast(
            "er",
            vec![("er/1".into(), Some("Old".into()))],
            Some("Margit, fog gate"),
            false,
        );
        assert_eq!(renamed.message, "Renamed to \"Margit, fog gate\"");
        assert_eq!(
            renamed.undo,
            Some(UndoAction::Rename {
                game: "er".into(),
                previous: vec![("er/1".into(), Some("Old".into()))],
            })
        );

        let with_hint = build_rename_toast("er", vec![("er/1".into(), None)], Some("Margit"), true);
        assert_eq!(
            with_hint.message,
            "Renamed to \"Margit\". Labelled snapshots are kept until you delete them."
        );

        let cleared =
            build_rename_toast("er", vec![("er/1".into(), Some("Old".into()))], None, true);
        assert_eq!(cleared.message, "Cleared label");
        assert_eq!(
            cleared.undo,
            Some(UndoAction::Rename {
                game: "er".into(),
                previous: vec![("er/1".into(), Some("Old".into()))],
            })
        );
    }

    #[test]
    fn label_retention_hint_fires_once_for_rotating_kinds_only() {
        let mut toasts = Toasts::default();
        assert!(!toasts.take_label_retention_hint(Some(SnapshotKind::Manual)));
        assert!(!toasts.take_label_retention_hint(None));
        assert!(toasts.take_label_retention_hint(Some(SnapshotKind::Quick)));
        assert!(!toasts.take_label_retention_hint(Some(SnapshotKind::Auto)));
        assert!(!toasts.take_label_retention_hint(Some(SnapshotKind::Safety)));
    }

    #[test]
    fn reset_attempts_toast_records_previous_count_for_undo() {
        let spec = build_reset_attempts_toast("er", "er/1", 18);
        assert_eq!(spec.message, "Reset attempts");
        assert_eq!(
            spec.undo,
            Some(UndoAction::ResetAttempts {
                game: "er".into(),
                id: "er/1".into(),
                previous: 18,
            })
        );

        let mut toasts = Toasts::default();
        toasts.remember_reset_attempts("er", "er/1", 18);
        let pending = toasts.take_pending_attempts("er/1").unwrap();
        assert_eq!(pending.game, "er");
        assert_eq!(pending.old_attempts, 18);
        assert!(!pending.is_undo);
        assert!(toasts.take_pending_attempts("er/1").is_none());

        toasts.remember_undo_attempts("er", "er/1");
        let undo_pending = toasts.take_pending_attempts("er/1").unwrap();
        assert!(undo_pending.is_undo);
    }

    fn ctrl_z() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }
    }

    #[test]
    fn show_snapshot_toast_keeps_the_target_and_has_no_undo() {
        let now = Instant::now();
        let mut queue = ToastQueue::default();
        queue.push_show_snapshot("ds3/20261213T000000.000Z".into(), now);
        assert_eq!(
            queue.items()[0].show_snapshot.as_deref(),
            Some("ds3/20261213T000000.000Z")
        );
        assert!(!queue.has_undo(now));
        assert!(queue.prune(now + UNDO_DURATION));
    }

    fn run_frame(
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
        f: impl FnMut(&mut egui::Ui),
    ) -> Duration {
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, f);
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay)
    }

    #[test]
    fn ctrl_z_triggers_undo_when_allowed_and_not_when_blocked() {
        let ctx = egui::Context::default();
        let t0 = Instant::now();
        let undo = UndoAction::Delete {
            game: "er".into(),
            ids: vec!["er/1".into()],
            quick_slot: None,
        };
        let mut queue = ToastQueue::default();
        queue.push_undo(
            ToastSpec {
                message: "Moved to Trash".into(),
                undo: Some(undo.clone()),
            },
            t0,
        );

        // Let the newly shown Area finish its sizing and fade-in pass, then
        // verify an idle frame schedules the exact remaining expiry (no busy-loop).
        run_frame(&ctx, 0.0, vec![], |ui| {
            queue.show(ui.ctx(), t0, 24.0, false, false);
        });
        run_frame(&ctx, 0.5, vec![], |ui| {
            queue.show(
                ui.ctx(),
                t0 + Duration::from_millis(500),
                24.0,
                false,
                false,
            );
        });
        let idle_delay = run_frame(&ctx, 1.0, vec![], |ui| {
            queue.show(ui.ctx(), t0 + Duration::from_secs(1), 24.0, false, false);
        });
        assert_eq!(idle_delay, Duration::from_secs(7));

        // Blocked while shortcuts aren't allowed (e.g. text field or dialog open).
        let mut blocked = ToastOutcome::default();
        run_frame(&ctx, 1.5, vec![ctrl_z()], |ui| {
            blocked = queue.show(
                ui.ctx(),
                t0 + Duration::from_millis(1500),
                24.0,
                false,
                false,
            );
        });
        assert_eq!(blocked.undo, None);
        assert_eq!(queue.items().len(), 1);

        // Allowed: Ctrl+Z consumes the toast and returns its UndoAction.
        let mut triggered = ToastOutcome::default();
        run_frame(&ctx, 2.0, vec![ctrl_z()], |ui| {
            triggered = queue.show(ui.ctx(), t0 + Duration::from_secs(2), 24.0, true, false);
        });
        assert_eq!(triggered.undo, Some(undo));
        assert!(queue.items().is_empty());

        // Error-only queue settles with no timed repaint (infinite delay).
        queue.push_error("restore failed", Some(1));
        run_frame(&ctx, 3.0, vec![], |ui| {
            queue.show(ui.ctx(), t0 + Duration::from_secs(3), 24.0, true, false);
        });
        run_frame(&ctx, 3.5, vec![], |ui| {
            queue.show(
                ui.ctx(),
                t0 + Duration::from_millis(3500),
                24.0,
                true,
                false,
            );
        });
        let error_delay = run_frame(&ctx, 4.0, vec![], |ui| {
            queue.show(ui.ctx(), t0 + Duration::from_secs(4), 24.0, true, false);
        });
        assert_eq!(error_delay, Duration::MAX);
    }
}
