//! The game view: account picker, practice controls and the tabs below.

use super::{
    FolderView, GameTab, SaveUiApp,
    checkpoint_card::{self, CardAction, CardInput},
};
use crate::{
    app_config::AppSettings,
    hub::{HubCommand, QuickAction},
    jobs::Job,
};
use eframe::egui::{self, RichText};
use savecore::types::DetectGame;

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

        self.checkpoint_card(ui, &game, &settings, chosen.as_deref());
        ui.add_space(4.0);
        self.game_controls(ui, &game, &settings);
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

    fn checkpoint_card(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        settings: &AppSettings,
        chosen_steam_id64: Option<&str>,
    ) {
        let (hub_busy, running) = {
            let state = self.deps.hub.state.lock().unwrap();
            (state.busy, state.running.contains(&game.slug))
        };
        let hotkeys_registered = self.deps.hotkeys.borrow().fully_registered();
        let hotkeys_route_to_game = settings.hotkeys_enabled
            && hotkeys_registered
            && self
                .deps
                .hub
                .hotkey_target_slug(settings.active_game.as_deref())
                .is_some_and(|(slug, blocked)| slug == game.slug && !blocked);

        let model = checkpoint_card::build_model(&CardInput {
            game_slug: &game.slug,
            quick: self.quick.as_ref(),
            snapshots: &self.snapshots,
            quick_change_busy: self.quick_change.busy(&game.slug),
            running,
            hub_busy,
            quicksave_key: &settings.quicksave_key,
            quickload_key: &settings.quickload_key,
            hotkeys_enabled: settings.hotkeys_enabled,
            hotkeys_route_to_game,
            hint_dismissed: settings.quickload_hint_dismissed,
            today: chrono::Local::now().date_naive(),
        });

        let flash = match &self.card_flash {
            Some((slug, at)) if slug == &game.slug => {
                let intensity = checkpoint_card::flash_intensity(at.elapsed());
                if intensity == 0.0 {
                    self.card_flash = None;
                }
                intensity
            }
            _ => 0.0,
        };

        let backdrop = if settings.show_game_art
            && let Some(appid) = game.steam_appid
        {
            let roots = self.deps.hub.steam_roots();
            let steam_id64 = chosen_steam_id64.map(str::to_string).or_else(|| {
                let mut ids = game
                    .save_candidates
                    .iter()
                    .filter(|candidate| candidate.exists)
                    .filter_map(|candidate| candidate.steam_id64.as_deref());
                let first = ids.next()?;
                ids.all(|other| other == first).then(|| first.to_string())
            });
            self.game_art
                .backdrop(ui.ctx(), &game.slug, appid, steam_id64.as_deref(), &roots)
        } else {
            None
        };

        if let Some(action) = checkpoint_card::show(ui, &model, flash, backdrop) {
            match action {
                CardAction::Quicksave => {
                    self.deps.hub.send(HubCommand::QuickFor {
                        action: QuickAction::Quicksave,
                        game: game.slug.clone(),
                    });
                }
                CardAction::Quickload => {
                    self.deps.hub.send(HubCommand::QuickFor {
                        action: QuickAction::Quickload,
                        game: game.slug.clone(),
                    });
                }
                CardAction::Step(selection) => {
                    if self.quick_change.start(&game.slug, selection.clone()) {
                        self.jobs.spawn(Job::SelectQuick {
                            game: game.slug.clone(),
                            selection,
                        });
                    }
                }
                CardAction::RevealSnapshot(id) => self.reveal_snapshot(id),
                CardAction::DismissHint => {
                    self.update_app_settings(|app| app.quickload_hint_dismissed = true);
                }
            }
        }
    }

    /// Game toggles and manual backup controls; relocated by #45 and #48.
    fn game_controls(&mut self, ui: &mut egui::Ui, game: &DetectGame, settings: &AppSettings) {
        ui.horizontal_wrapped(|ui| {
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
