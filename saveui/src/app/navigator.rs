//! The top bar and the game and folder navigator.

use super::{FolderView, GameTab, SaveUiApp, View, dialogs::Dialog, settings::CloseTarget};
use crate::{
    hub::{AutoStatus, KEYS_HIDDEN_HELP},
    icons::{self, Icon, IconButton},
    jobs::Job,
    theme,
};
use eframe::egui::{self, RichText};

impl SaveUiApp {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(crate::APP_NAME);
            ui.separator();
            if ui
                .add_enabled(!self.jobs.busy(), egui::Button::new("Refresh"))
                .clicked()
            {
                self.jobs.spawn(Job::Refresh);
            }
            let settings_label = if self.view == View::Settings {
                "Back"
            } else {
                "Settings"
            };
            if ui.button(settings_label).clicked() {
                if self.view == View::Settings {
                    self.request_close_settings(CloseTarget::Game);
                } else {
                    self.open_settings();
                }
            }
        });
    }

    pub(super) fn games_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Games");
        ui.add_space(4.0);
        if self.games.is_empty() {
            ui.label("No supported games found in your Steam libraries.");
            return;
        }
        let height = ui.available_height();
        let games_height = if self.view == View::Game && self.selected_game().is_some() {
            // Keep the Folders heading and its button visible with a long game list.
            height * 0.5
        } else {
            height
        };
        egui::ScrollArea::vertical()
            .id_salt("game_list")
            .max_height(games_height)
            .show(ui, |ui| self.game_list(ui));
        if self.view == View::Game && self.selected_game().is_some() {
            ui.separator();
            self.folder_navigator(ui);
        }
    }

    fn game_list(&mut self, ui: &mut egui::Ui) {
        let colors = theme::tokens(ui.ctx());
        let settings = self.settings();
        let (auto, running, keys_hidden) = {
            let state = self.deps.hub.state.lock().unwrap();
            (
                state.auto.clone(),
                state.running.clone(),
                state.keys_hidden.clone(),
            )
        };
        let games = self.games.clone();
        for game in games {
            let selected = self.selected_game.as_deref() == Some(&game.slug);
            let is_running = running.contains(&game.slug);
            let mut name = RichText::new(&game.name).strong();
            if is_running && !selected {
                name = name.color(colors.good);
            }
            let response = ui.selectable_label(selected, name);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                if is_running {
                    ui.label(
                        RichText::new("RUNNING")
                            .small()
                            .strong()
                            .color(colors.on_good)
                            .background_color(colors.good),
                    )
                    .on_hover_text("Hotkeys act on this game while it's the only one running.");
                }
                if settings.hotkeys_enabled && keys_hidden.contains(&game.slug) {
                    ui.colored_label(colors.warn, "hotkeys blocked")
                        .on_hover_text(format!(
                            "The game runs as administrator. {KEYS_HIDDEN_HELP}"
                        ));
                }
                if settings.active_game.as_deref() == Some(&game.slug) {
                    ui.label(RichText::new("hotkey target").weak());
                }
                match auto.get(&game.slug) {
                    Some(AutoStatus::Watching { .. }) => {
                        ui.label(RichText::new("auto-backup").weak());
                    }
                    Some(AutoStatus::Failed(reason)) => {
                        ui.colored_label(colors.warn, "auto-backup off")
                            .on_hover_text(reason);
                    }
                    None => {}
                }
            });
            if response.clicked() {
                if self.view == View::Settings {
                    self.request_close_settings(CloseTarget::SelectGame(game.slug.clone()));
                } else {
                    self.select_game(game.slug.clone());
                }
            }
            ui.add_space(4.0);
        }
    }

    fn folder_navigator(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Folders");
            self.new_folder_button(ui);
        });
        let folders = self.folders.as_ref().map(|folders| folders.folders.clone());
        let unfiled = self
            .folders
            .as_ref()
            .map_or(0, |folders| folders.unfiled_count);
        egui::ScrollArea::vertical()
            .id_salt("folder_list")
            .show(ui, |ui| {
                self.folder_row(
                    ui,
                    FolderView::All,
                    format!("All snapshots ({})", self.snapshots.len()),
                );
                self.folder_row(ui, FolderView::Unfiled, format!("Unfiled ({unfiled})"));
                for folder in folders.into_iter().flatten() {
                    self.folder_row(
                        ui,
                        FolderView::Folder(folder.name.clone()),
                        format!("{} ({})", folder.name, folder.snapshot_count),
                    );
                }
                self.folder_row(
                    ui,
                    FolderView::Trash,
                    format!("Trash ({})", self.trash.len()),
                );
            });
    }

    fn folder_row(&mut self, ui: &mut egui::Ui, view: FolderView, label: String) {
        let selected = self.tab == GameTab::Snapshots && self.folder_view == view;
        let clicked = if let FolderView::Folder(name) = &view {
            ui.push_id(name, |ui| {
                let accessible_name = format!("Folder {label}");
                let response = ui
                    .selectable_label(selected, (icons::atom(Icon::Folder), label))
                    .accessible_name(accessible_name);
                response.context_menu(|ui| self.folder_menu(ui, name));
                response.clicked()
            })
            .inner
        } else {
            ui.selectable_label(selected, label).clicked()
        };
        if clicked {
            self.select_folder_view(view);
        }
    }

    pub(super) fn select_folder_view(&mut self, view: FolderView) {
        self.tab = GameTab::Snapshots;
        if self.folder_view != view {
            self.folder_view = view;
            self.confirm_forever = false;
        }
    }

    pub(super) fn folder_toolbar(&mut self, ui: &mut egui::Ui) {
        let FolderView::Folder(name) = self.folder_view.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.strong(&name);
            let more = icons::icon_button(ui, Icon::More, "Folder actions");
            egui::Popup::menu(&more).show(|ui| self.folder_menu(ui, &name));
            self.new_folder_button(ui);
        });
    }

    fn new_folder_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add(
                IconButton::new(Icon::FolderPlus, "New folder")
                    .tooltip("New folder (Ctrl+Shift+N)"),
            )
            .clicked()
        {
            self.open_folder_dialog(Dialog::name(None));
        }
    }

    fn folder_menu(&mut self, ui: &mut egui::Ui, name: &str) {
        if ui.button("Rename…").clicked() {
            ui.close();
            self.open_folder_dialog(Dialog::name(Some(name.into())));
        }
        if ui.button("Remove…").clicked() {
            ui.close();
            self.open_folder_dialog(Dialog::remove(name.into()));
        }
    }
}
