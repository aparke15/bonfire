//! The top bar and the games panel.

use super::{SaveUiApp, View};
use crate::{
    hub::{AutoStatus, KEYS_HIDDEN_HELP},
    jobs::Job,
    theme,
    theme_settings::ThemeSettings,
};
use eframe::egui::{self, RichText};

impl SaveUiApp {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.heading(crate::APP_NAME);
                    ui.label(RichText::new(crate::APP_SUBTITLE).weak());
                });
                ui.label(RichText::new(crate::APP_TAGLINE).small().italics().weak());
            });
            ui.separator();
            if ui
                .add_enabled(!self.jobs.busy(), egui::Button::new("Refresh"))
                .clicked()
            {
                self.error = None;
                self.jobs.spawn(Job::Refresh);
            }
            let settings_label = if self.view == View::Settings {
                "Back"
            } else {
                "Settings"
            };
            if ui.button(settings_label).clicked() {
                self.view = if self.view == View::Settings {
                    View::Game
                } else {
                    View::Settings
                };
                self.settings_form = None;
                self.theme_settings = ThemeSettings::default();
            }
            if self.jobs.busy() || self.deps.hub.state.lock().unwrap().busy {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let settings = self.settings();
                let target = settings
                    .active_game
                    .as_deref()
                    .and_then(|slug| self.games.iter().find(|game| game.slug == slug))
                    .map(|game| game.name.clone())
                    .unwrap_or_else(|| "the running game".into());
                let hotkeys = self.deps.hotkeys.borrow();
                ui.label(
                    RichText::new(format!("Hotkeys: {} (for {target})", hotkeys.summary())).weak(),
                )
                .on_hover_text(format!(
                    "{}\n\nHotkeys act on the supported game that is running; when none (or \
                         several) are running, on the game marked \"hotkey target\".",
                    hotkeys.details()
                ));
            });
        });
    }

    pub(super) fn games_panel(&mut self, ui: &mut egui::Ui) {
        let colors = theme::tokens(ui.ctx());
        ui.heading("Games");
        ui.add_space(4.0);
        if self.games.is_empty() {
            ui.label("No supported games found in your Steam libraries.");
            return;
        }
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
                self.view = View::Game;
                self.select_game(game.slug.clone());
            }
            ui.add_space(4.0);
        }
    }
}
