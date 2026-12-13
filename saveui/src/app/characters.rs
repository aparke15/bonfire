//! The Characters tab: copy a character into a slot of the live save.

use super::{
    GameTab, SaveUiApp,
    format::{kind_name, when},
};
use crate::{jobs::Job, theme};
use eframe::egui::{self, RichText};
use savecore::types::{CopyCharacterRequest, DetectGame};

impl SaveUiApp {
    /// Opens Characters with snapshot `id` as the source.
    pub(super) fn copy_character_from(&mut self, id: String) {
        self.tab = GameTab::Characters;
        self.characters.from = None;
        self.load_characters(true);
        if self.characters.source.as_deref() != Some(&id) {
            self.characters.source = Some(id);
            self.characters.source_file = None;
        }
        self.load_characters(false);
    }

    pub(super) fn characters_view(&mut self, ui: &mut egui::Ui, game: &DetectGame) {
        let colors = theme::tokens(ui.ctx());
        ui.label(
            RichText::new(
                "Copy a character from your save or any snapshot into a slot of your save. \
                 Close the game first; your save is kept as a safety snapshot before anything changes.",
            )
            .weak(),
        );
        let running = self
            .deps
            .hub
            .state
            .lock()
            .unwrap()
            .running
            .contains(&game.slug);
        let snapshots = self.snapshots.clone();
        let mut source = self.characters.source.clone();
        let mut source_file = self.characters.source_file.clone();
        let source_name = |id: &Option<String>| match id {
            None => "Your save (live)".to_string(),
            Some(id) => snapshots
                .iter()
                .find(|snapshot| &snapshot.id == id)
                .map(|snapshot| {
                    let mut text = format!("{}  {}", when(snapshot), kind_name(snapshot));
                    if let Some(label) = &snapshot.label {
                        text.push_str(&format!("  “{label}”"));
                    }
                    text
                })
                .unwrap_or_else(|| id.clone()),
        };
        let mut from = self.characters.from;
        let mut to = self.characters.to;
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.strong("Copy from");
            egui::ComboBox::from_id_salt("character_source")
                .width(320.0)
                .selected_text(source_name(&source))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut source, None, source_name(&None));
                    for snapshot in &snapshots {
                        let id = Some(snapshot.id.clone());
                        let text = source_name(&id);
                        ui.selectable_value(&mut source, id, text);
                    }
                });
            match &self.characters.source_slots {
                None => {
                    ui.label("Loading…");
                }
                Some(Err(error)) => {
                    ui.colored_label(colors.warn, error);
                }
                Some(Ok(result)) => {
                    if result.files.len() > 1 {
                        let mut file = Some(result.file.clone());
                        egui::ComboBox::from_id_salt("character_source_file")
                            .selected_text(result.file.clone())
                            .show_ui(ui, |ui| {
                                for name in &result.files {
                                    ui.selectable_value(&mut file, Some(name.clone()), name);
                                }
                            });
                        if file.as_deref() != Some(result.file.as_str()) {
                            source_file = file;
                        }
                    }
                    for slot in &result.slots {
                        if !slot.active {
                            continue;
                        }
                        let mut text = format!(
                            "{}. {}  (level {})",
                            slot.slot,
                            slot.name.as_deref().unwrap_or("(unnamed)"),
                            slot.level
                        );
                        if !slot.checksum_ok {
                            text.push_str("  damaged");
                        }
                        let response = ui.add_enabled(
                            slot.checksum_ok,
                            egui::Button::selectable(from == Some(slot.slot), text),
                        );
                        if response.clicked() {
                            from = Some(slot.slot);
                        }
                    }
                    if !result.slots.iter().any(|slot| slot.active) {
                        ui.label("No characters here.");
                    }
                }
            }

            let ui = &mut columns[1];
            ui.strong("Into your save");
            match &self.characters.live_slots {
                None => {
                    ui.label("Loading…");
                }
                Some(Err(error)) => {
                    ui.colored_label(colors.warn, error);
                }
                Some(Ok(result)) => {
                    ui.label(RichText::new(&result.file).weak());
                    for slot in &result.slots {
                        let text = if slot.active {
                            format!(
                                "{}. {}  (level {})",
                                slot.slot,
                                slot.name.as_deref().unwrap_or("(unnamed)"),
                                slot.level
                            )
                        } else {
                            format!("{}. empty", slot.slot)
                        };
                        let rich = if slot.active {
                            RichText::new(text)
                        } else {
                            RichText::new(text).weak()
                        };
                        if ui.selectable_label(to == Some(slot.slot), rich).clicked() {
                            to = Some(slot.slot);
                        }
                    }
                }
            }
        });
        if to != self.characters.to {
            self.characters.replace = false;
        }
        self.characters.from = from;
        self.characters.to = to;
        if source != self.characters.source {
            self.characters.source = source;
            self.characters.source_file = None;
            self.load_characters(false);
        } else if source_file != self.characters.source_file {
            self.characters.source_file = source_file;
            self.load_characters(false);
        }

        ui.separator();
        let (Some(Ok(source)), Some(Ok(live))) =
            (&self.characters.source_slots, &self.characters.live_slots)
        else {
            return;
        };
        let (Some(from), Some(to)) = (self.characters.from, self.characters.to) else {
            ui.label("Pick a character on the left and a slot on the right.");
            return;
        };
        let name = source.slots[from - 1]
            .name
            .clone()
            .unwrap_or_else(|| "the character".into());
        let occupant = live.slots[to - 1].active.then(|| {
            live.slots[to - 1]
                .name
                .clone()
                .unwrap_or_else(|| "a character".into())
        });
        ui.label(format!("Copy {name} into slot {to} of your save."));
        if source.steam_id64 != live.steam_id64 {
            ui.label(
                RichText::new(format!(
                    "This character belongs to another Steam account ({}); it will be moved to yours ({}).",
                    source.steam_id64, live.steam_id64
                ))
                .color(colors.warn),
            );
        }
        if source.file != live.file && !live.files.contains(&source.file) {
            ui.colored_label(colors.warn, format!("Your save has no {}.", source.file));
        }
        if let Some(occupant) = &occupant {
            ui.checkbox(
                &mut self.characters.replace,
                format!("Replace {occupant} (kept in the safety snapshot)"),
            );
        }
        if running {
            ui.colored_label(colors.warn, "Close the game first.");
        }
        let ready =
            !running && (occupant.is_none() || self.characters.replace) && !self.jobs.busy();
        if ui
            .add_enabled(ready, egui::Button::new("Copy character"))
            .clicked()
        {
            self.jobs.spawn(Job::CopyCharacter(CopyCharacterRequest {
                game_slug: game.slug.clone(),
                from_snapshot: self.characters.source.clone(),
                from_file: Some(source.file.clone()),
                from_slot: from,
                to_file: None,
                to_slot: to,
                // The core applies the configured Steam account.
                steam_id64: None,
                replace: occupant.is_some() && self.characters.replace,
            }));
        }
    }
}
