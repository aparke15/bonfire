//! The details panel of the selected snapshot. It opens with the selection
//! and closes with Esc or its ✕. It reads the snapshot's metadata cheaply and
//! hashes the archive only once the panel shows it, one hash at a time.

use super::{
    FolderView, GameTab, SaveUiApp, View,
    checkpoint_card::marker_for_game,
    format::{kind_title, when},
    snapshot_menu::{Item, MenuContext, MenuTarget, State, item_action, snapshot_menu, state},
    snapshots::SnapshotAction,
};
use crate::{
    icons::{self, Icon, IconButton, Tone},
    jobs::Job,
    theme,
};
use eframe::egui::{self, RichText, text::CCursorRange};
use savecore::types::{
    DetectGame, ShowSnapshotResult, SnapshotIntegrity, SnapshotSummary, SnapshotWarning,
};

/// Below this width beside the navigator, the panel floats over the table
/// instead of taking room from it.
const DOCKED_MIN_WIDTH: f32 = 760.0;
const PANEL_WIDTH: f32 = 280.0;

/// Which details answers the window still wants. Each selection is a new
/// generation, and answers for older ones are dropped. Selecting only reads
/// metadata; the archive is hashed when the panel asks ([`Self::verify`]),
/// and at most one hash runs at a time: one asked for while another runs
/// waits, and a newer selection replaces it. So clicking quickly through
/// rows never queues a hash per row.
#[derive(Debug, Default)]
pub(super) struct Inspector {
    generation: u64,
    /// The generation the running hash is for.
    running: Option<u64>,
    /// The current selection's hash, waiting for the running one.
    queued: Option<String>,
    /// The current selection's hash was asked for.
    asked: bool,
}

impl Inspector {
    /// A new selection (or none): the metadata read to run for it.
    pub(super) fn select(&mut self, id: Option<&str>) -> Option<Job> {
        self.generation += 1;
        self.queued = None;
        self.asked = false;
        id.map(|id| Job::Details {
            id: id.to_owned(),
            request: self.generation,
            verify: false,
        })
    }

    /// The panel shows `id`, the current selection: hash its archive, once.
    /// Returns the job to run now, if no other hash is running.
    pub(super) fn verify(&mut self, id: &str) -> Option<Job> {
        if std::mem::replace(&mut self.asked, true) {
            return None;
        }
        self.queued = Some(id.to_owned());
        self.next()
    }

    fn next(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        let id = self.queued.take()?;
        self.running = Some(self.generation);
        Some(Job::Details {
            id,
            request: self.generation,
            verify: true,
        })
    }

    /// A details answer came back. Returns whether it is for the current
    /// selection, and the hash to start next, if one was waiting.
    pub(super) fn finish(&mut self, request: u64, verify: bool) -> (bool, Option<Job>) {
        if verify {
            self.running = None;
        }
        (request == self.generation, self.next())
    }

    /// The current selection's archive is being hashed, or waits to be.
    fn checking(&self) -> bool {
        self.queued.is_some() || self.running == Some(self.generation)
    }
}

impl SaveUiApp {
    /// The selected snapshot as last listed, or as its details read it.
    fn selected_summary(&self) -> Option<SnapshotSummary> {
        let id = self.selected_snapshot.as_deref()?;
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .or_else(|| {
                self.details
                    .as_ref()
                    .map(|details| &details.snapshot)
                    .filter(|snapshot| snapshot.id == id)
            })
            .cloned()
    }

    /// The panel, docked on the right or, in a narrow window, floating. Call
    /// it after the navigator and before the central panel.
    pub(super) fn details_panel(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        let game = self.selected_game().cloned();
        let shown = self.view == View::Game
            && self.tab == GameTab::Snapshots
            && self.folder_view != FolderView::Trash;
        let (Some(game), Some(summary)) = (
            game.filter(|_| shown),
            self.selected_summary().filter(|_| shown),
        ) else {
            return;
        };
        if self.details_open
            && self.dialog.is_none()
            && self.restore.is_none()
            && self.rename.is_none()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(&ctx)
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.details_open = false;
        }

        let mut actions = Vec::new();
        let floating = root.available_rect_before_wrap().width() < DOCKED_MIN_WIDTH;
        if floating {
            let mut open = self.details_open;
            egui::Window::new("Snapshot details")
                .id(egui::Id::unique("details_window"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(PANEL_WIDTH)
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 48.0))
                .show(&ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("details")
                        .max_height(ctx.content_rect().height() * 0.6)
                        .show(ui, |ui| {
                            self.details_contents(ui, &game, &summary, &mut actions)
                        });
                });
            self.details_open &= open;
        } else {
            let mut open = self.details_open;
            egui::Panel::right("details")
                .resizable(true)
                .drag_to_open(false)
                .default_size(PANEL_WIDTH)
                .size_range(240.0..=420.0)
                .show_collapsible(root, &mut open, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong("Details");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    IconButton::new(Icon::Close, "Close details")
                                        .tooltip("Close details (Esc)"),
                                )
                                .clicked()
                            {
                                self.details_open = false;
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("details")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.details_contents(ui, &game, &summary, &mut actions)
                        });
                });
            self.details_open &= open;
        }
        for action in actions {
            self.dispatch(&ctx, &game.slug, action);
        }
    }

    fn details_contents(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        summary: &SnapshotSummary,
        actions: &mut Vec<SnapshotAction>,
    ) {
        let colors = theme::tokens(ui.ctx());
        let details = self
            .details
            .clone()
            .filter(|details| details.snapshot.id == summary.id);
        // The panel shows it: now the archive is worth hashing.
        if let Some(details) = &details
            && details.snapshot.integrity == SnapshotIntegrity::Unchecked
            && let Some(job) = self.inspector.verify(&summary.id)
        {
            self.jobs.spawn(job);
        }
        let quick_slot = self
            .quick
            .as_ref()
            .is_some_and(|quick| quick.current.as_deref() == Some(summary.id.as_str()));
        let writing = self.jobs.writing() || self.deps.hub.state.lock().unwrap().busy;
        let folders = self
            .folders
            .as_ref()
            .map(|folders| folders.folders.clone())
            .unwrap_or_default();
        let selection = self.multi_selection();
        let target = MenuTarget {
            snapshot: summary,
            quick_slot,
            context: MenuContext {
                folders: &folders,
                characters: game.characters,
                writing,
                selection: &selection,
            },
        };

        self.label_field(ui, summary, &target, actions);
        ui.label(
            RichText::new(format!("{} · {}", kind_title(summary), when(summary))).color(colors.dim),
        );
        if quick_slot {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                icons::paint_toned(ui, rect, marker_for_game(&game.slug), Tone::Accent);
                ui.label("Quick slot: Quickload restores this");
            });
        }
        ui.add_space(4.0);

        egui::Grid::new("details_facts")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Folder").color(colors.dim));
                ui.label(summary.folder.as_deref().unwrap_or("Unfiled"));
                ui.end_row();
                ui.label(RichText::new("Location").color(colors.dim));
                ui.horizontal(|ui| {
                    match summary.location.as_deref() {
                        Some(location) => ui.label(location),
                        None => ui.label(RichText::new("None").color(colors.dim)),
                    };
                    let set = state(&target, Item::SetLocation);
                    let response =
                        ui.add_enabled(set == State::Enabled, egui::Button::new("Set…").small());
                    if response.clicked()
                        && let Some(action) = item_action(&target, Item::SetLocation)
                    {
                        actions.push(action);
                    }
                    explain(response, &set, "Set location (L)");
                });
                ui.end_row();
                if summary.attempts > 0 {
                    ui.label(RichText::new("Attempts").color(colors.dim));
                    ui.label(summary.attempts.to_string());
                    ui.end_row();
                }
                let account = details
                    .as_ref()
                    .and_then(|details| details.metadata.as_ref())
                    .and_then(|metadata| metadata.steam_id64.clone())
                    .or_else(|| summary.steam_id64.clone());
                if let Some(account) = account {
                    ui.label(RichText::new("Steam account").color(colors.dim));
                    ui.label(account);
                    ui.end_row();
                }
                ui.label(RichText::new("Archive").color(colors.dim));
                self.integrity_label(ui, summary, details.as_ref());
                ui.end_row();
            });

        let metadata = details
            .as_ref()
            .and_then(|details| details.metadata.as_ref());
        if let Some(notes) = metadata.and_then(|metadata| metadata.notes.as_deref()) {
            ui.add_space(4.0);
            ui.label(RichText::new("Notes").color(colors.dim));
            ui.label(notes);
        }
        for warning in &summary.warnings {
            ui.colored_label(colors.warn, warning_text(*warning));
        }
        if let Some(metadata) = metadata {
            egui::CollapsingHeader::new(format!("Files ({})", metadata.files.len()))
                .id_salt("details_files")
                .default_open(false)
                .show(ui, |ui| {
                    for file in &metadata.files {
                        ui.label(
                            RichText::new(format!(
                                "{}  ({} KB)",
                                file.path,
                                file.size.div_ceil(1024)
                            ))
                            .color(colors.dim),
                        );
                    }
                });
        }

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let quick = state(&target, Item::MakeQuickSlot);
            let pending = self.quick_change.pending(&game.slug) == Some(summary.id.as_str());
            let response = ui.add_enabled(
                quick == State::Enabled && !pending,
                egui::Button::new(if quick == State::Current {
                    "Quick slot"
                } else {
                    "Make quick slot"
                }),
            );
            if response.clicked() {
                actions.push(SnapshotAction::MakeQuickSlot {
                    id: summary.id.clone(),
                });
            }
            explain(response, &quick, "Quickload will restore this snapshot");
            if pending {
                ui.spinner();
            }

            let restore = state(&target, Item::Restore);
            let response = ui.add_enabled(restore == State::Enabled, egui::Button::new("Restore…"));
            if response.clicked() {
                actions.push(SnapshotAction::OpenRestore {
                    id: summary.id.clone(),
                });
            }
            explain(response, &restore, "Put this snapshot back over your save");

            let more = ui.add(IconButton::new(Icon::More, "More actions"));
            if let Some(action) = egui::Popup::menu(&more)
                .accessible_name("Snapshot actions")
                .show(|ui| snapshot_menu(ui, &target))
                .and_then(|shown| shown.inner)
            {
                actions.push(action);
            }
        });
    }

    /// The label, renamed in place: Enter or clicking elsewhere saves, Esc
    /// cancels, and an empty label clears it.
    fn label_field(
        &mut self,
        ui: &mut egui::Ui,
        summary: &SnapshotSummary,
        target: &MenuTarget,
        actions: &mut Vec<SnapshotAction>,
    ) {
        let saved = summary.label.clone().unwrap_or_default();
        let id = egui::Id::unique("details_label").with(&summary.id);
        let rename = state(target, Item::Rename);
        // Until it's being edited, the field follows the snapshot.
        if !ui.memory(|memory| memory.has_focus(id)) && !self.focus_label {
            self.label_edit.clone_from(&saved);
        }
        let mut edit = ui
            .add_enabled_ui(rename == State::Enabled, |ui| {
                egui::TextEdit::singleline(&mut self.label_edit)
                    .id(id)
                    .hint_text(kind_title(summary))
                    .font(egui::TextStyle::Heading)
                    .desired_width(f32::INFINITY)
                    .show(ui)
            })
            .inner;
        let response = edit.response.response.clone();
        let response = match &rename {
            State::Disabled(reason) => response.on_disabled_hover_text(*reason),
            _ => response.on_hover_text("Click to rename"),
        };
        // Rename from the snapshot menu: the label, selected.
        if std::mem::take(&mut self.focus_label) && rename == State::Enabled {
            response.request_focus();
            edit.state
                .cursor
                .set_char_range(Some(CCursorRange::select_all_str(&self.label_edit)));
            edit.state.store(ui.ctx(), response.id);
        }
        if response.lost_focus() {
            let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
            let label = self.label_edit.trim().to_owned();
            if cancelled {
                self.label_edit = saved;
            } else if label != saved {
                actions.push(SnapshotAction::Rename {
                    id: summary.id.clone(),
                    label: label.clone(),
                });
                // Shown at once; the list reload after the job confirms it.
                if let Some(snapshot) = self.snapshots.iter_mut().find(|s| s.id == summary.id) {
                    snapshot.label = (!label.is_empty()).then_some(label);
                }
            }
        }
    }

    fn integrity_label(
        &self,
        ui: &mut egui::Ui,
        summary: &SnapshotSummary,
        details: Option<&ShowSnapshotResult>,
    ) {
        let colors = theme::tokens(ui.ctx());
        let integrity = details.map_or(summary.integrity, |details| details.snapshot.integrity);
        match integrity {
            SnapshotIntegrity::Verified => {
                ui.colored_label(colors.good, "Checksum verified");
            }
            SnapshotIntegrity::Mismatch => {
                ui.colored_label(colors.bad, "Doesn't match its checksum");
            }
            SnapshotIntegrity::Unavailable => {
                ui.colored_label(colors.warn, "Incomplete or unreadable");
            }
            SnapshotIntegrity::Unchecked if details.is_none() || self.inspector.checking() => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking…").color(colors.dim));
                });
            }
            SnapshotIntegrity::Unchecked => {
                ui.label(RichText::new("Not checked").color(colors.dim));
            }
        }
    }
}

/// The tooltip of a details button: what it does, or why it can't.
fn explain(response: egui::Response, state: &State, what: &str) {
    match state {
        State::Disabled(reason) => {
            response.on_disabled_hover_text(*reason);
        }
        State::Current => {
            response.on_disabled_hover_text(super::snapshot_table::QUICK_SLOT_TOOLTIP);
        }
        State::Enabled => {
            response.on_hover_text(what);
        }
    }
}

fn warning_text(warning: SnapshotWarning) -> &'static str {
    match warning {
        SnapshotWarning::MissingMetadata => "metadata.json is missing (incomplete snapshot)",
        SnapshotWarning::InvalidMetadata => "metadata.json is unreadable",
        SnapshotWarning::UnsupportedFormatVersion => "Made by an incompatible version",
        SnapshotWarning::MissingArchive => "payload.zip is missing",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(job: Option<Job>) -> (String, u64, bool) {
        match job {
            Some(Job::Details {
                id,
                request,
                verify,
            }) => (id, request, verify),
            other => panic!("expected a details job, got {other:?}"),
        }
    }

    #[test]
    fn clicking_quickly_through_rows_never_queues_a_hash_per_row() {
        let mut inspector = Inspector::default();
        let mut hashes = Vec::new();
        let mut reads = Vec::new();
        for row in 0..20 {
            let id = format!("ds3/{row}");
            let (read, request, verify) = details(inspector.select(Some(&id)));
            assert_eq!(read, id);
            assert!(!verify, "selecting a row only reads its metadata");
            reads.push(request);
            // Worst case: every row's panel asks for its hash right away.
            hashes.extend(inspector.verify(&id));
            assert!(inspector.verify(&id).is_none(), "asked once per selection");
        }
        assert_eq!(hashes.len(), 1, "one hash runs; the rest never queue");

        // Every metadata read but the last is stale.
        let last = *reads.last().unwrap();
        for request in reads {
            let (current, next) = inspector.finish(request, false);
            assert_eq!(current, request == last);
            assert!(next.is_none());
        }

        // The first row's hash finishes, stale; only the last row's starts.
        let (_, first, _) = details(hashes.pop());
        let (current, next) = inspector.finish(first, true);
        assert!(!current);
        let (id, request, verify) = details(next);
        assert_eq!((id.as_str(), request, verify), ("ds3/19", last, true));
        assert!(inspector.checking());

        let (current, next) = inspector.finish(request, true);
        assert!(current);
        assert!(next.is_none());
        assert!(!inspector.checking());
    }

    #[test]
    fn a_hash_waiting_for_a_deselected_row_is_dropped() {
        let mut inspector = Inspector::default();
        let (_, first, _) = details(inspector.select(Some("ds3/a")));
        let (_, running, _) = details(inspector.verify("ds3/a"));
        inspector.select(Some("ds3/b"));
        assert!(inspector.verify("ds3/b").is_none());
        // Nothing selected now: b's hash isn't wanted any more.
        assert!(inspector.select(None).is_none());
        assert!(!inspector.checking());
        let (current, next) = inspector.finish(running, true);
        assert!(!current);
        assert!(next.is_none());
        assert_eq!(first, running);
    }
}
