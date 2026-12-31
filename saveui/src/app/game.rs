//! The game view: header, practice controls and the tabs below.

use super::{
    FolderView, GameTab, SaveUiApp,
    checkpoint_card::{self, CardAction, CardInput},
    empty_state,
    settings::SettingsSection,
};
use crate::{
    app_config::AppSettings,
    file_manager,
    hub::{HubCommand, LogLevel, QuickAction},
    icons::{self, Icon, IconButton, Tone},
    jobs::Job,
    theme,
};
use camino::Utf8PathBuf;
use eframe::egui::{self, RichText};
use savecore::{resolve, types::DetectGame};

/// The save folder backups of `game` read, for Steam account `chosen`.
fn save_dir<'a>(game: &'a DetectGame, chosen: Option<&str>) -> Option<&'a str> {
    let candidates = game
        .save_candidates
        .iter()
        .filter(|candidate| chosen.is_none() || candidate.steam_id64.as_deref() == chosen);
    resolve::select_best_candidate(candidates).map(|candidate| candidate.path.as_str())
}

impl SaveUiApp {
    pub(super) fn game_view(&mut self, ui: &mut egui::Ui) {
        let Some(game) = self.selected_game().cloned() else {
            if self.games.is_empty() {
                self.no_games(ui);
            } else {
                ui.label("Select a game.");
            }
            return;
        };
        let settings = self.settings();
        let chosen = self.deps.hub.configured_steam_id64(&game.slug);
        let save_dir = save_dir(&game, chosen.as_deref());
        ui.push_id(&game.slug, |ui| {
            self.game_header(ui, &game, &settings, chosen.as_deref(), save_dir);
        });
        ui.add_space(6.0);

        self.checkpoint_card(ui, &game, &settings, chosen.as_deref());
        ui.add_space(4.0);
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
                    self.load_characters(true, true);
                }
            });
        } else {
            self.tab = GameTab::Snapshots;
        }
        match self.tab {
            GameTab::Snapshots => self.snapshot_browser(ui, &game, save_dir.is_some(), &settings),
            GameTab::Characters => self.characters_view(ui, &game),
        }
    }

    fn no_games(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.modal_open();
        let (refresh, settings) = empty_state::show(
            ui,
            Icon::Bonfire,
            "No games found",
            "Bonfire looks in your Steam libraries. Refresh after installing a supported game, or set the Steam folder.",
            |ui| {
                let refresh = ui
                    .add_enabled(enabled && !self.jobs.busy(), egui::Button::new("Refresh"))
                    .clicked();
                let settings = ui
                    .add_enabled(enabled, egui::Button::new("Set Steam folder…"))
                    .clicked();
                (refresh, settings)
            },
        );
        if refresh {
            self.jobs.spawn(Job::Refresh);
        }
        if settings {
            self.open_settings_section(SettingsSection::Locations);
        }
    }

    fn game_header(
        &mut self,
        ui: &mut egui::Ui,
        game: &DetectGame,
        settings: &AppSettings,
        chosen: Option<&str>,
        save_dir: Option<&str>,
    ) {
        let accounts = game
            .save_candidates
            .iter()
            .filter(|candidate| candidate.exists)
            .filter_map(|candidate| candidate.steam_id64.as_deref())
            .collect::<Vec<_>>();
        let running = self.deps.hub.is_running(&game.slug);
        let mut pick = chosen;
        ui.horizontal_wrapped(|ui| {
            ui.heading(&game.name);
            if running {
                running_chip(ui);
            }
            let auto = settings.auto_backup.contains(&game.slug);
            if toggle_chip(
                ui,
                "Auto-backup",
                auto,
                "Snapshot the save when it changes and when the game exits, while the app runs.",
            ) {
                self.update_app_settings(|app| {
                    app.auto_backup.retain(|slug| slug != &game.slug);
                    if !auto {
                        app.auto_backup.push(game.slug.clone());
                    }
                });
            }
            let target = settings.active_game.as_deref() == Some(&game.slug);
            if toggle_chip(
                ui,
                "Hotkey target",
                target,
                "Hotkeys act on this game when it is one of several running. The tray menu acts on it when no game is running.",
            ) {
                self.update_app_settings(|app| app.active_game = (!target).then(|| game.slug.clone()));
            }
            let more = ui.add(IconButton::new(Icon::More, "Game menu"));
            egui::Popup::menu(&more).show(|ui| {
                self.game_menu(ui, &game.slug, save_dir, &accounts, &mut pick);
            });
        });

        ui.horizontal(|ui| {
            if accounts.len() > 1 || chosen.is_some() {
                let label = ui.label(RichText::new("Steam account").weak());
                egui::ComboBox::from_id_salt("steam_account")
                    .selected_text(pick.unwrap_or("choose one"))
                    .show_ui(ui, |ui| steam_account_options(ui, &accounts, &mut pick))
                    .response
                    .labelled_by(label.id);
            }
            if let Some(dir) = save_dir {
                ui.add(egui::Label::new(RichText::new(format!("Saves: {dir}")).weak()).truncate());
            } else if self.tab == GameTab::Characters
                || self.folder_view != FolderView::All
                || !self.snapshots.is_empty()
            {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "No save folder yet. Play until the game saves, then refresh.",
                        )
                        .weak(),
                    )
                    .truncate(),
                );
            }
        });
        if pick != chosen {
            self.set_steam_account(&game.slug, pick.map(str::to_owned));
        }
    }

    fn game_menu<'a>(
        &self,
        ui: &mut egui::Ui,
        slug: &str,
        save_dir: Option<&str>,
        accounts: &[&'a str],
        pick: &mut Option<&'a str>,
    ) {
        if let Some(dir) = save_path_action(ui, "Open save folder", save_dir) {
            self.open_game_folder(dir.into(), false);
        }
        if ui.button("Open backup folder").clicked() {
            match self.deps.hub.context() {
                Ok(ctx) => self.open_game_folder(ctx.settings().backup_root.join(slug), true),
                Err(error) => self.deps.hub.log(
                    LogLevel::Warning,
                    format!("couldn't find the backup folder: {error}"),
                ),
            }
            ui.close();
        }
        if let Some(dir) = save_path_action(ui, "Copy save path", save_dir) {
            ui.ctx().copy_text(dir.to_owned());
        }
        ui.add_enabled_ui(!accounts.is_empty() || pick.is_some(), |ui| {
            ui.menu_button("Steam account", |ui| {
                steam_account_options(ui, accounts, pick)
            });
        });
    }

    fn open_game_folder(&self, dir: Utf8PathBuf, create_if_missing: bool) {
        let hub = self.deps.hub.clone();
        std::thread::spawn(move || {
            let result = (|| {
                if create_if_missing {
                    std::fs::create_dir_all(&dir)?;
                }
                file_manager::open_folder(dir.as_std_path())
            })();
            if let Err(error) = result {
                hub.log(
                    LogLevel::Warning,
                    format!("couldn't open {dir} in the file manager: {error}"),
                );
            }
        });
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
            show_attempt_count: settings.show_attempt_count,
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
                    self.quicksave_for(&game.slug);
                }
                CardAction::Quickload => {
                    self.deps.hub.send(HubCommand::QuickFor {
                        action: QuickAction::Quickload,
                        game: game.slug.clone(),
                    });
                }
                CardAction::Step(selection) => {
                    self.select_quick(&game.slug, selection);
                }
                CardAction::RevealSnapshot(id) => self.reveal_snapshot(id),
                CardAction::DismissHint => {
                    self.update_app_settings(|app| app.quickload_hint_dismissed = true);
                }
            }
        }
    }

    pub(super) fn quicksave_for(&self, game: &str) {
        self.deps.hub.send(HubCommand::QuickFor {
            action: QuickAction::Quicksave,
            game: game.to_owned(),
        });
    }
}

fn running_chip(ui: &mut egui::Ui) {
    let tokens = theme::tokens(ui.ctx());
    egui::Frame::new()
        .corner_radius(u8::MAX)
        .stroke(egui::Stroke::new(1.0, tokens.line))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 3.5, Tone::Good.color(&tokens));
                ui.label("Running");
            });
        });
}

fn toggle_chip(ui: &mut egui::Ui, label: &str, active: bool, tooltip: &str) -> bool {
    let mut chip = egui::Button::new(label)
        .selected(active)
        .corner_radius(u8::MAX);
    if active {
        chip = chip.right_text(icons::atom(Icon::Check));
    }
    ui.add(chip).on_hover_text(tooltip).clicked()
}

fn save_path_action<'a>(ui: &mut egui::Ui, label: &str, path: Option<&'a str>) -> Option<&'a str> {
    if ui
        .add_enabled(path.is_some(), egui::Button::new(label))
        .on_disabled_hover_text("No save folder found for this game and account.")
        .clicked()
    {
        ui.close();
        path
    } else {
        None
    }
}

fn steam_account_options<'a>(ui: &mut egui::Ui, accounts: &[&'a str], pick: &mut Option<&'a str>) {
    for &account in accounts {
        if ui.selectable_value(pick, Some(account), account).clicked() {
            ui.close();
        }
    }
    if ui.selectable_value(pick, None, "automatic").clicked() {
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{api, test_support::Fixture, types::BackupRequest};

    #[test]
    fn the_header_shows_the_folder_backups_read() {
        let fixture = Fixture::ds3();
        let other = "76561198000000001";
        fixture.add_steam_account(other, b"other save");
        let ctx = fixture.ctx();
        let game = &api::detect_games(&ctx).unwrap().games[0];
        let backed_up = |account: Option<&str>| {
            let request = BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: account.map(str::to_string),
                ..Default::default()
            };
            api::backup_game(&ctx, &request).unwrap().source_save_path
        };

        for account in [None, Some(other)] {
            assert_eq!(save_dir(game, account), Some(&*backed_up(account)));
        }
    }
}
