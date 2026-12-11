//! The game view: account picker, practice controls and the tabs below.

use super::{
    FolderView, GameTab, SaveUiApp,
    format::{short_id, when},
};
use crate::{
    app_config::AppSettings,
    hub::{HubCommand, QuickAction},
    jobs::Job,
    theme,
};
use eframe::egui::{self, RichText};
use savecore::types::{DetectGame, QuickSelection};

impl SaveUiApp {
    pub(super) fn game_view(&mut self, ui: &mut egui::Ui) {
        let Some(game) = self.selected_game().cloned() else {
            ui.label("Select a game.");
            return;
        };
        let settings = self.settings();
        ui.heading(&game.name);

        // Steam account picker (only when it matters).
        let accounts = game
            .save_candidates
            .iter()
            .filter(|candidate| candidate.exists)
            .filter_map(|candidate| candidate.steam_id64.clone())
            .collect::<Vec<_>>();
        let chosen = self.steam_id_for(&game.slug);
        if accounts.len() > 1 || chosen.is_some() {
            ui.horizontal(|ui| {
                ui.label("Steam account:");
                let mut pick = chosen.clone();
                egui::ComboBox::from_id_salt("steam_account")
                    .selected_text(pick.clone().unwrap_or_else(|| "choose one".into()))
                    .show_ui(ui, |ui| {
                        for account in &accounts {
                            ui.selectable_value(&mut pick, Some(account.clone()), account);
                        }
                        ui.selectable_value(&mut pick, None, "automatic");
                    });
                if pick != chosen {
                    self.set_steam_account(&game.slug, pick);
                }
            });
        }
        let save_dir = game
            .save_candidates
            .iter()
            .find(|candidate| {
                candidate.exists && (chosen.is_none() || candidate.steam_id64 == chosen)
            })
            .map(|candidate| candidate.path.clone());
        ui.label(
            RichText::new(match &save_dir {
                Some(dir) => format!("Saves: {dir}"),
                None => "No save folder found yet; play until the game saves once.".into(),
            })
            .weak(),
        );
        ui.add_space(6.0);

        self.practice_controls(ui, &game, &settings);
        ui.separator();
        if game.characters {
            ui.horizontal(|ui| {
                let before = self.tab;
                ui.selectable_value(
                    &mut self.tab,
                    GameTab::Snapshots,
                    RichText::new("Snapshots").strong(),
                );
                ui.selectable_value(
                    &mut self.tab,
                    GameTab::Characters,
                    RichText::new("Characters").strong(),
                );
                if before != self.tab && self.tab == GameTab::Characters {
                    self.load_characters(true);
                    self.load_characters(false);
                }
            });
        } else {
            self.tab = GameTab::Snapshots;
        }
        match self.tab {
            GameTab::Snapshots => self.snapshot_browser(ui, &game),
            GameTab::Characters => self.characters_view(ui, &game),
        }
    }

    fn practice_controls(&mut self, ui: &mut egui::Ui, game: &DetectGame, settings: &AppSettings) {
        let hub_busy = self.deps.hub.state.lock().unwrap().busy;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!hub_busy, egui::Button::new("Quicksave"))
                .on_hover_text(format!("Hotkey: {}", settings.quicksave_key))
                .clicked()
            {
                self.deps.hub.send(HubCommand::QuickFor {
                    action: QuickAction::Quicksave,
                    game: game.slug.clone(),
                });
            }
            let quick = self.quick.as_ref();
            let current = quick.and_then(|quick| quick.current.as_ref());
            if ui
                .add_enabled(
                    !hub_busy && current.is_some(),
                    egui::Button::new("Quickload"),
                )
                .on_hover_text(format!(
                    "Hotkey: {}. Do it at the title screen, then load your character.",
                    settings.quickload_key
                ))
                .clicked()
            {
                self.deps.hub.send(HubCommand::QuickFor {
                    action: QuickAction::Quickload,
                    game: game.slug.clone(),
                });
            }
            ui.separator();
            if let Some(problem) = quick.and_then(|quick| quick.problem.as_deref()) {
                ui.colored_label(
                    theme::tokens(ui.ctx()).warn,
                    "Quick slot unreadable. Pick a snapshot and click “Use for quickload”.",
                )
                .on_hover_text(problem);
            } else if let Some(id) = current {
                let when = self
                    .snapshots
                    .iter()
                    .find(|snapshot| &snapshot.id == id)
                    .map(when)
                    .unwrap_or_else(|| short_id(id).to_string());
                ui.label(format!("Quickload restores {when}"));
            } else {
                ui.label("No quicksave yet");
            }
            let has_quicksaves = quick.is_some_and(|quick| !quick.quicksaves.is_empty());
            for (label, selection, enabled) in [
                ("Older", QuickSelection::Older, current.is_some()),
                ("Newer", QuickSelection::Newer, current.is_some()),
                ("Newest", QuickSelection::Newest, has_quicksaves),
            ] {
                if ui
                    .add_enabled(enabled, egui::Button::new(label).small())
                    .clicked()
                {
                    self.jobs.spawn(Job::SelectQuick {
                        game: game.slug.clone(),
                        selection,
                    });
                }
            }
        });
        ui.horizontal(|ui| {
            let mut auto = settings.auto_backup.contains(&game.slug);
            if ui
                .checkbox(&mut auto, "Auto-backup")
                .on_hover_text("Snapshot the save when it changes and when the game exits, while the app runs.")
                .changed()
            {
                let slug = game.slug.clone();
                self.update_app_settings(|app| {
                    app.auto_backup.retain(|game| game != &slug);
                    if auto {
                        app.auto_backup.push(slug);
                    }
                });
            }
            let mut target = settings.active_game.as_deref() == Some(&game.slug);
            if ui
                .checkbox(&mut target, "Hotkey target")
                .on_hover_text("Hotkeys act on this game when no other supported game is running.")
                .changed()
            {
                let slug = game.slug.clone();
                self.update_app_settings(|app| app.active_game = target.then_some(slug));
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.backup_label)
                    .hint_text("label (optional)")
                    .desired_width(180.0),
            );
            if ui.add_enabled(!self.jobs.busy(), egui::Button::new("Back up now")).clicked() {
                let folder = match &self.folder_view {
                    FolderView::Folder(name) => Some(name.clone()),
                    _ => None,
                };
                self.jobs.spawn(Job::Backup {
                    game: game.slug.clone(),
                    label: self.backup_label.clone(),
                    folder,
                });
            }
            if let FolderView::Folder(name) = &self.folder_view {
                ui.label(RichText::new(format!("into \"{name}\"")).weak());
            }
        });
    }
}
