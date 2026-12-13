//! The trash: deleted snapshots, restoring them and deleting them for good.

use super::{
    SaveUiApp,
    format::{kind_name, local_time, when},
};
use crate::{
    jobs::{Job, Organize},
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::DetectGame;

impl SaveUiApp {
    pub(super) fn trash_browser(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let colors = theme::tokens(ui.ctx());
        let days = self
            .core_settings
            .as_ref()
            .map(|settings| settings.retention.trash_days);
        ui.label(
            RichText::new(match days {
                Some(0) => {
                    "Deleted snapshots stay here until you delete them for good.".to_string()
                }
                Some(days) => format!(
                    "Deleted snapshots stay here for {days} days, then are deleted for good."
                ),
                None => String::new(),
            })
            .weak(),
        );
        let entries = self.trash.clone();
        ui.columns(2, |columns| {
            egui::ScrollArea::vertical()
                .id_salt("trash")
                .auto_shrink([false, false])
                .show(&mut columns[0], |ui| {
                    if entries.is_empty() {
                        ui.label("The trash is empty.");
                    }
                    for entry in &entries {
                        let summary = &entry.summary;
                        let mut text = format!("{}  {}", when(summary), kind_name(summary));
                        if let Some(label) = &summary.label {
                            text.push_str(&format!("  “{label}”"));
                        }
                        let selected = self.selected_trash.as_deref() == Some(&summary.id);
                        if ui.selectable_label(selected, text).clicked() {
                            self.selected_trash = Some(summary.id.clone());
                            self.confirm_forever = false;
                        }
                    }
                });
            let ui = &mut columns[1];
            let selected = self
                .selected_trash
                .as_ref()
                .and_then(|id| entries.iter().find(|entry| &entry.summary.id == id));
            match selected {
                Some(entry) => {
                    let summary = &entry.summary;
                    ui.strong(when(summary));
                    ui.label(RichText::new(&summary.id).weak());
                    ui.label(format!("Kind: {}", kind_name(summary)));
                    if let Some(folder) = &summary.folder {
                        ui.label(format!("Folder: {folder}"));
                    }
                    if let Some(at) = &entry.trashed_at {
                        ui.label(format!("Deleted {}", local_time(at)));
                    }
                    if let Some(at) = &entry.expires_at {
                        ui.label(
                            RichText::new(format!("Deleted for good after {}", local_time(at)))
                                .weak(),
                        );
                    }
                    if ui.button("Restore from trash").clicked() {
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::RestoreFromTrash {
                                ids: vec![summary.id.clone()],
                                restore_quick_slot: None,
                            },
                        });
                    }
                    ui.separator();
                    ui.checkbox(
                        &mut self.confirm_forever,
                        "I understand this can't be undone",
                    );
                    if ui
                        .add_enabled(
                            self.confirm_forever,
                            egui::Button::new(RichText::new("Delete for good").color(colors.bad)),
                        )
                        .clicked()
                    {
                        self.confirm_forever = false;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::DeleteForever {
                                ids: Some(vec![summary.id.clone()]),
                            },
                        });
                    }
                }
                None if !entries.is_empty() => {
                    ui.label("Select a deleted snapshot to restore it.");
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut self.confirm_forever,
                        "I understand this can't be undone",
                    );
                    if ui
                        .add_enabled(
                            self.confirm_forever,
                            egui::Button::new(
                                RichText::new(format!("Empty trash ({})", entries.len()))
                                    .color(colors.bad),
                            ),
                        )
                        .clicked()
                    {
                        self.confirm_forever = false;
                        self.jobs.spawn(Job::Organize {
                            game: game.slug.clone(),
                            action: Organize::DeleteForever { ids: None },
                        });
                    }
                }
                None => {}
            }
        });
    }
}
