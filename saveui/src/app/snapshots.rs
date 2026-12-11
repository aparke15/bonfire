//! The snapshot browser and its folder bar.

use super::{
    FolderView, SaveUiApp,
    format::{kind_name, when},
};
use crate::{
    jobs::{Job, Organize},
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::DetectGame;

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
        self.folder_bar(ui, game);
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
                .show(&mut columns[1], |ui| self.details_pane(ui, game));
        });
    }

    /// All / Unfiled / each folder / Trash, plus folder management.
    fn folder_bar(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let folders = self
            .folders
            .as_ref()
            .map(|folders| folders.folders.clone())
            .unwrap_or_default();
        let unfiled = self
            .folders
            .as_ref()
            .map_or(0, |folders| folders.unfiled_count);
        let mut choice = None;
        ui.horizontal_wrapped(|ui| {
            let mut tab = |ui: &mut egui::Ui, view: FolderView, text: String| {
                if ui
                    .selectable_label(self.folder_view == view, text)
                    .clicked()
                {
                    choice = Some(view);
                }
            };
            tab(
                ui,
                FolderView::All,
                format!("All ({})", self.snapshots.len()),
            );
            tab(ui, FolderView::Unfiled, format!("Unfiled ({unfiled})"));
            for folder in &folders {
                tab(
                    ui,
                    FolderView::Folder(folder.name.clone()),
                    format!("{} ({})", folder.name, folder.snapshot_count),
                );
            }
            tab(
                ui,
                FolderView::Trash,
                format!("Trash ({})", self.trash.len()),
            );
            ui.separator();
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.new_folder)
                    .hint_text("new folder")
                    .desired_width(110.0),
            );
            let entered =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(
                    !self.new_folder.trim().is_empty(),
                    egui::Button::new("Add folder"),
                )
                .clicked()
                || entered)
                && !self.new_folder.trim().is_empty()
            {
                self.jobs.spawn(Job::Organize {
                    game: game.slug.clone(),
                    action: Organize::CreateFolder {
                        name: std::mem::take(&mut self.new_folder),
                    },
                });
            }
        });
        if let Some(view) = choice
            && view != self.folder_view
        {
            self.folder_view = view;
            self.folder_rename = None;
            self.confirm_forever = false;
        }

        let FolderView::Folder(name) = self.folder_view.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            match &mut self.folder_rename {
                Some(new_name) => {
                    ui.add(egui::TextEdit::singleline(new_name).desired_width(160.0));
                    if ui.button("Save name").clicked() {
                        let to = new_name.clone();
                        self.folder_rename = None;
                        if !to.trim().is_empty() && to.trim() != name {
                            self.folder_view = FolderView::Folder(to.trim().to_string());
                            self.jobs.spawn(Job::Organize {
                                game: game.slug.clone(),
                                action: Organize::RenameFolder { from: name.clone(), to },
                            });
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.folder_rename = None;
                    }
                }
                None => {
                    if ui.small_button("Rename folder").clicked() {
                        self.folder_rename = Some(name.clone());
                    }
                    if ui
                        .small_button("Remove folder")
                        .on_hover_text("Its snapshots stay, unfiled.")
                        .clicked()
                    {
                        self.folder_view = FolderView::All;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::RemoveFolder { name: name.clone() },
                        });
                    }
                    ui.label(
                        RichText::new("Backups made here go into this folder. Filed snapshots are never rotated out.")
                            .weak(),
                    );
                }
            }
        });
    }
}
