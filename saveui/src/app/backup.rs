//! Manual snapshots from the snapshot toolbar.

use super::{
    FolderView, GameTab, KindFilter, SaveUiApp, View, snapshot_menu::WAIT, snapshot_table,
};
use crate::{
    hub::LogLevel,
    icons::{Icon, IconButton},
    jobs::{Job, Outcome},
};
use chrono::NaiveDateTime;
use eframe::egui;
use savecore::{
    locations,
    types::{BackupResult, FolderInfo, LocationInfo, SnapshotSummary},
};

#[derive(Default)]
struct BackupOptions {
    label: String,
    folder: Option<String>,
    location: String,
}

impl BackupOptions {
    fn for_view(view: &FolderView) -> Self {
        let folder = match view {
            FolderView::Folder(name) => Some(name.clone()),
            FolderView::All | FolderView::Unfiled | FolderView::Location(_) | FolderView::Trash => {
                None
            }
        };
        // A snapshot made while a location is in view is made there, so it
        // shows in that view.
        let location = match view {
            FolderView::Location(name) => name.clone(),
            _ => String::new(),
        };
        Self {
            folder,
            location,
            ..Self::default()
        }
    }

    fn job(&self, game: String) -> Job {
        Job::Backup {
            game,
            label: self.label.clone(),
            folder: self.folder.clone(),
            location: locations::normalize(Some(&self.location)),
        }
    }
}

pub(super) struct BackupDialog {
    options: BackupOptions,
    locations: Vec<LocationInfo>,
    focus_label: bool,
    pending: bool,
}

enum DialogResponse {
    Cancel,
    Submit,
}

impl BackupDialog {
    fn show(
        &mut self,
        ctx: &egui::Context,
        folders: &[FolderInfo],
        busy: bool,
    ) -> Option<DialogResponse> {
        let popup_open = egui::Popup::is_any_open(ctx);
        let modal = egui::Modal::new(egui::Id::unique("backup_dialog")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Back up");
            ui.add_enabled_ui(!self.pending, |ui| {
                let label = ui.label("Label (optional)");
                let edit = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.options.label)
                            .desired_width(f32::INFINITY)
                            .return_key(None),
                    )
                    .labelled_by(label.id);
                if !ui.is_sizing_pass() && std::mem::take(&mut self.focus_label) {
                    edit.request_focus();
                }

                let folder_label = ui.label("Folder");
                egui::ComboBox::from_id_salt("backup_folder")
                    .selected_text(self.options.folder.as_deref().unwrap_or("Unfiled"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.options.folder, None, "Unfiled");
                        for folder in folders {
                            ui.selectable_value(
                                &mut self.options.folder,
                                Some(folder.name.clone()),
                                format!("\"{}\"", folder.name),
                            );
                        }
                    })
                    .response
                    .labelled_by(folder_label.id);

                let location_label = ui.label("Location (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.options.location)
                        .desired_width(f32::INFINITY)
                        .return_key(None),
                )
                .labelled_by(location_label.id);
                if !self.locations.is_empty() {
                    egui::ComboBox::from_id_salt("backup_locations")
                        .selected_text("Use a saved location")
                        .show_ui(ui, |ui| {
                            for location in &self.locations {
                                ui.selectable_value(
                                    &mut self.options.location,
                                    location.name.clone(),
                                    &location.name,
                                );
                            }
                        });
                }
            });

            ui.horizontal(|ui| {
                let cancel = ui
                    .add_enabled(!self.pending, egui::Button::new("Cancel"))
                    .clicked();
                let submit = ui
                    .add_enabled(!busy, egui::Button::new("Back up"))
                    .on_disabled_hover_text(WAIT)
                    .clicked();
                if self.pending {
                    ui.spinner();
                }
                let enter = !popup_open
                    && !egui::Popup::is_any_open(ctx)
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    });
                if cancel {
                    Some(DialogResponse::Cancel)
                } else if !busy && (submit || enter) {
                    Some(DialogResponse::Submit)
                } else {
                    None
                }
            })
            .inner
        });
        if modal.should_close() && !self.pending {
            Some(DialogResponse::Cancel)
        } else {
            modal.inner
        }
    }
}

/// Resolve the selection against the refreshed table, whose filters may have
/// changed while the snapshot was being written.
pub(super) enum BackupSelection {
    SelectIfVisible(String),
    Reveal(String),
}

fn visible_in_table(
    snapshot: &SnapshotSummary,
    folder_view: &FolderView,
    kinds: KindFilter,
    text_filter: &str,
    now: NaiveDateTime,
) -> bool {
    folder_view.shows(snapshot)
        && kinds.shows(snapshot)
        && snapshot_table::matches_text_filter(
            snapshot,
            snapshot_table::local_created(snapshot),
            now,
            text_filter,
        )
}

impl SaveUiApp {
    pub(super) fn backup_busy(&self) -> bool {
        self.jobs.busy() || self.deps.hub.state.lock().unwrap().busy
    }

    pub(super) fn backup_button(&mut self, ui: &mut egui::Ui, game: &str) {
        let enabled = !self.modal_open() && !self.backup_busy();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let options_clicked = ui
                    .add(IconButton::new(Icon::ChevronDown, "Back up options (Ctrl+B)").frame(true))
                    .clicked();
                let primary_clicked = ui.button("+ Back up").clicked();
                if options_clicked {
                    self.open_backup_dialog();
                } else if primary_clicked {
                    self.backup_here(game);
                }
            });
        })
        .response
        .on_disabled_hover_text(WAIT);
    }

    pub(super) fn backup_here(&mut self, game: &str) {
        let options = BackupOptions::for_view(&self.folder_view);
        self.jobs.spawn(options.job(game.to_owned()));
    }

    pub(super) fn backup_shortcut(&mut self, ctx: &egui::Context) {
        if self.view == View::Game
            && self.selected_game().is_some()
            && !self.modal_open()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx)
            && !self.backup_busy()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::B))
        {
            self.open_backup_dialog();
        }
    }

    fn open_backup_dialog(&mut self) {
        self.backup_dialog = Some(BackupDialog {
            options: BackupOptions::for_view(&self.folder_view),
            // The core's list_locations grouping over the already loaded snapshots.
            locations: locations::summarize(&self.snapshots),
            focus_label: true,
            pending: false,
        });
    }

    pub(super) fn show_backup_dialog(&mut self, ctx: &egui::Context) {
        let busy = self.backup_busy();
        let Some(dialog) = self.backup_dialog.as_mut() else {
            return;
        };
        let folders = self
            .folders
            .as_ref()
            .map_or(&[][..], |folders| folders.folders.as_slice());
        match dialog.show(ctx, folders, busy || dialog.pending) {
            Some(DialogResponse::Cancel) => self.backup_dialog = None,
            Some(DialogResponse::Submit) => {
                if let Some(game) = self.selected_game.clone() {
                    dialog.pending = true;
                    self.jobs.spawn(dialog.options.job(game));
                }
            }
            None => {}
        }
    }

    pub(super) fn finish_backup(&mut self, game: &str, result: Outcome<BackupResult>) {
        match result {
            Ok(backup) => {
                self.deps.hub.log(
                    LogLevel::Info,
                    format!("Backed up {game} as {}", backup.display_id()),
                );
                if self.selected_game.as_deref() == Some(game) {
                    self.backup_dialog = None;
                    self.pending_backup_selection =
                        backup.snapshot_id.map(BackupSelection::SelectIfVisible);
                    self.reload_snapshots();
                } else if let Some(id) = backup.snapshot_id {
                    self.toasts.push_show_snapshot(id);
                }
            }
            Err(error) => {
                if let Some(dialog) = &mut self.backup_dialog {
                    dialog.pending = false;
                }
                self.log_error(format!("backup failed: {error}"));
            }
        }
    }

    pub(super) fn finish_backup_selection(&mut self) {
        match self.pending_backup_selection.take() {
            Some(BackupSelection::SelectIfVisible(id)) => {
                let visible = self.view == View::Game
                    && self.tab == GameTab::Snapshots
                    && !self.modal_open()
                    && self
                        .snapshots
                        .iter()
                        .find(|snapshot| snapshot.id == id)
                        .is_some_and(|snapshot| {
                            visible_in_table(
                                snapshot,
                                &self.folder_view,
                                self.filter,
                                &self.text_filter,
                                chrono::Local::now().naive_local(),
                            )
                        });
                if visible {
                    self.reveal_snapshot(id);
                    self.toasts.push_info("Snapshot created");
                } else {
                    self.toasts.push_show_snapshot(id);
                }
            }
            Some(BackupSelection::Reveal(id)) => {
                if self.snapshots.iter().any(|snapshot| snapshot.id == id) {
                    self.reveal_snapshot(id);
                } else if id.split_once('/').map(|(game, _)| game) == self.selected_game.as_deref()
                {
                    self.toasts
                        .push_info("This snapshot is no longer available");
                }
            }
            None => {}
        }
    }

    pub(super) fn show_backed_up_snapshot(&mut self, id: String) {
        if self.view == View::Settings {
            self.request_close_settings(super::settings::CloseTarget::Game);
            if self.view == View::Settings {
                self.toasts.push_show_snapshot(id);
                return;
            }
        }
        if self.snapshots.iter().any(|snapshot| snapshot.id == id) {
            self.reveal_snapshot(id);
        } else if let Some((game, _)) = id.split_once('/')
            && self.games.iter().any(|detected| detected.slug == game)
        {
            if self.selected_game.as_deref() == Some(game) {
                self.reload_snapshots();
            } else {
                self.select_game(game.to_owned());
            }
            self.pending_backup_selection = Some(BackupSelection::Reveal(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{snapshot::SnapshotKind, types::SnapshotIntegrity};

    #[test]
    fn only_named_folder_views_file_new_snapshots() {
        for view in [FolderView::All, FolderView::Unfiled, FolderView::Trash] {
            assert_eq!(BackupOptions::for_view(&view).folder, None);
        }
        assert_eq!(
            BackupOptions::for_view(&FolderView::Folder("Trash".into()))
                .folder
                .as_deref(),
            Some("Trash")
        );
    }

    #[test]
    fn a_location_view_makes_new_snapshots_there_unfiled() {
        let options = BackupOptions::for_view(&FolderView::Location("Stormhill".into()));
        assert_eq!(options.folder, None);
        assert_eq!(options.location, "Stormhill");
        for view in [
            FolderView::All,
            FolderView::Unfiled,
            FolderView::Folder("Bosses".into()),
        ] {
            assert_eq!(BackupOptions::for_view(&view).location, "");
        }
    }

    #[test]
    fn backup_job_carries_the_chosen_folder_label_and_optional_location() {
        let mut options = BackupOptions {
            label: "Before the bridge".into(),
            folder: Some("Practice".into()),
            location: "  Altus Plateau ".into(),
        };
        let Job::Backup {
            game,
            label,
            folder,
            location,
        } = options.job("elden-ring".into())
        else {
            panic!("expected a backup job");
        };
        assert_eq!(game, "elden-ring");
        assert_eq!(label, "Before the bridge");
        assert_eq!(folder.as_deref(), Some("Practice"));
        assert_eq!(location.as_deref(), Some("Altus Plateau"));

        options.location = "  ".into();
        assert!(matches!(
            options.job("elden-ring".into()),
            Job::Backup { location: None, .. }
        ));
    }

    #[test]
    fn selecting_the_new_snapshot_respects_all_table_filters() {
        let snapshot = SnapshotSummary {
            id: "ds3/20261213T000000.000Z".into(),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind: Some(SnapshotKind::Manual),
            label: Some("Before the bridge".into()),
            folder: Some("Practice".into()),
            location: None,
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        };
        let kinds = KindFilter::default();
        let now = chrono::Local::now().naive_local();
        let shows = |view, kinds, text| visible_in_table(&snapshot, &view, kinds, text, now);
        assert!(shows(FolderView::All, kinds, ""));
        assert!(shows(
            FolderView::Folder("Practice".into()),
            kinds,
            "BRIDGE"
        ));
        assert!(!shows(FolderView::Trash, kinds, ""));
        assert!(!shows(FolderView::Unfiled, kinds, ""));
        assert!(!shows(FolderView::Folder("Other".into()), kinds, ""));
        assert!(!shows(FolderView::All, kinds, "other"));
        assert!(!shows(
            FolderView::All,
            KindFilter {
                manual: false,
                ..kinds
            },
            ""
        ));
    }

    #[test]
    fn enter_submits_from_the_label_field_and_escape_cancels() {
        let ctx = egui::Context::default();
        let mut dialog = BackupDialog {
            options: BackupOptions::default(),
            locations: Vec::new(),
            focus_label: true,
            pending: false,
        };
        let mut run_frame = |key: Option<egui::Key>, busy| {
            let mut response = None;
            let events = key
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .into_iter()
                .collect();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                response = dialog.show(ui.ctx(), &[], busy).or(response.take());
            });
            output.textures_delta.clear();
            response
        };
        run_frame(None, false);
        run_frame(None, false);
        assert!(ctx.text_edit_focused());
        assert!(matches!(
            run_frame(Some(egui::Key::Enter), false),
            Some(DialogResponse::Submit)
        ));
        assert!(run_frame(Some(egui::Key::Enter), true).is_none());
        assert!(matches!(
            run_frame(Some(egui::Key::Escape), false),
            Some(DialogResponse::Cancel)
        ));
    }
}
