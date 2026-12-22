//! The Characters tab: copy a character into a slot of the live save.

use super::{
    CharactersTab, GameTab, SaveUiApp,
    format::{kind_name, when},
};
use crate::{jobs::Job, theme};
use eframe::egui::{self, RichText};
use savecore::types::{CharactersResult, CopyCharacterRequest, DetectGame, SnapshotSummary};

/// What the source picker calls the live save.
const LIVE_SOURCE: &str = "Your save (live)";

/// One read of character slots for the tab: the live save's main file
/// (`live`), or the source's `file` of `snapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CharacterRead {
    pub live: bool,
    pub snapshot: Option<String>,
    pub file: Option<String>,
}

impl CharactersTab {
    /// Whether the source is the live save's main file, which the live
    /// side shows too: one read of it then fills both sides.
    fn source_is_live(&self) -> bool {
        self.source.is_none() && self.source_file.is_none()
    }

    /// Starts reading the live side (`live`) and the source side
    /// (`source`): clears what the reads will replace, and returns them.
    /// Reading either side reads both when the source is the live save's
    /// main file, so the two always show the same reading.
    pub(super) fn start_reads(&mut self, live: bool, source: bool) -> Vec<CharacterRead> {
        let shared = self.source_is_live();
        let read_live = live || (source && shared);
        let read_source = source && !shared;
        let mut reads = Vec::new();
        if read_live {
            self.live_slots = None;
            reads.push(CharacterRead {
                live: true,
                snapshot: None,
                file: None,
            });
        }
        if read_source || (read_live && shared) {
            self.source_slots = None;
            self.from = None;
        }
        if read_source {
            reads.push(CharacterRead {
                live: false,
                snapshot: self.source.clone(),
                file: self.source_file.clone(),
            });
        }
        reads
    }

    /// Takes a finished read; one the tab no longer asks for is dropped.
    pub(super) fn finish_read(
        &mut self,
        live: bool,
        snapshot: Option<String>,
        result: Result<CharactersResult, String>,
    ) {
        if live {
            if self.source_is_live() {
                self.source_slots = Some(result.clone());
            }
            self.live_slots = Some(result);
        } else if snapshot == self.source {
            self.source_slots = Some(result);
        }
    }
}

/// What the source picker calls `snapshot`.
fn snapshot_name(snapshot: &SnapshotSummary) -> String {
    let mut text = format!("{}  {}", when(snapshot), kind_name(snapshot));
    if let Some(label) = &snapshot.label {
        text.push_str(&format!("  “{label}”"));
    }
    text
}

impl SaveUiApp {
    /// Opens Characters with snapshot `id` as the source.
    pub(super) fn copy_character_from(&mut self, id: String) {
        self.tab = GameTab::Characters;
        self.characters.from = None;
        if self.characters.source.as_deref() != Some(&id) {
            self.characters.source = Some(id);
            self.characters.source_file = None;
        }
        self.load_characters(true, true);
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
        let mut source = self.characters.source.clone();
        let mut source_file = self.characters.source_file.clone();
        let selected_source = match &source {
            None => LIVE_SOURCE.to_string(),
            Some(id) => self
                .snapshots
                .iter()
                .find(|snapshot| &snapshot.id == id)
                .map_or_else(|| id.clone(), snapshot_name),
        };
        let mut from = self.characters.from;
        let mut to = self.characters.to;
        ui.columns(2, |columns| {
            let ui = &mut columns[0];
            ui.strong("Copy from");
            egui::ComboBox::from_id_salt("character_source")
                .width(320.0)
                .selected_text(selected_source)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut source, None, LIVE_SOURCE);
                    for snapshot in &self.snapshots {
                        let id = Some(snapshot.id.clone());
                        ui.selectable_value(&mut source, id, snapshot_name(snapshot));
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
                        let mut text = format!("{}. {}", slot.slot, slot.label());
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
                            format!("{}. {}", slot.slot, slot.label())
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
            self.load_characters(false, true);
        } else if source_file != self.characters.source_file {
            self.characters.source_file = source_file;
            self.load_characters(false, true);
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
            .unwrap_or_else(|| format!("the character in slot {from}"));
        let occupant = live.slots[to - 1].active.then(|| {
            live.slots[to - 1]
                .name
                .clone()
                .unwrap_or_else(|| "a character".into())
        });
        ui.label(format!("Copy {name} into slot {to} of your save."));
        // Some games' saves don't record the account (Dark Souls Remastered).
        if let (Some(theirs), Some(yours)) = (&source.steam_id64, &live.steam_id64)
            && theirs != yours
        {
            ui.label(
                RichText::new(format!(
                    "This character belongs to another Steam account ({theirs}); it will be moved to yours ({yours})."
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

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str = "elden-ring/20000101T000000.000Z";

    fn live_read() -> CharacterRead {
        CharacterRead {
            live: true,
            snapshot: None,
            file: None,
        }
    }

    /// A read of `file` at `location`.
    fn slots(location: &str, file: &str) -> Result<CharactersResult, String> {
        Ok(CharactersResult {
            game_slug: "elden-ring".into(),
            snapshot: None,
            location: location.into(),
            files: vec!["ER0000.co2".into(), "ER0000.sl2".into()],
            file: file.into(),
            steam_id64: None,
            slots: Vec::new(),
        })
    }

    /// Where a side's slots were read, and from which file.
    fn shown(side: &Option<Result<CharactersResult, String>>) -> Option<(&str, &str)> {
        let result = side.as_ref()?.as_ref().ok()?;
        Some((result.location.as_str(), result.file.as_str()))
    }

    #[test]
    fn one_read_of_the_live_save_fills_both_sides() {
        let mut tab = CharactersTab::default();
        // Opening the tab, copying within the live save, and picking the
        // live save as the source each read it once, for both sides.
        for (n, (live, source)) in [(true, true), (true, false), (false, true)]
            .into_iter()
            .enumerate()
        {
            tab.from = Some(1);
            assert_eq!(tab.start_reads(live, source), [live_read()]);
            assert!(tab.live_slots.is_none() && tab.source_slots.is_none());
            assert_eq!(tab.from, None);
            let location = format!("save, read {n}");
            tab.finish_read(true, None, slots(&location, "ER0000.sl2"));
            assert_eq!(shown(&tab.live_slots), Some((&*location, "ER0000.sl2")));
            assert_eq!(shown(&tab.source_slots), shown(&tab.live_slots));
        }
        // Nothing asked for: nothing read, nothing cleared.
        assert_eq!(tab.start_reads(false, false), []);
        assert!(tab.live_slots.is_some() && tab.source_slots.is_some());
    }

    #[test]
    fn a_snapshot_source_is_read_on_its_own_and_switching_back_rereads_the_save() {
        let mut tab = CharactersTab::default();
        tab.start_reads(true, true);
        tab.finish_read(true, None, slots("save", "ER0000.sl2"));

        tab.source = Some(SNAPSHOT.into());
        let snapshot_read = CharacterRead {
            live: false,
            snapshot: Some(SNAPSHOT.into()),
            file: None,
        };
        assert_eq!(
            tab.start_reads(false, true),
            std::slice::from_ref(&snapshot_read)
        );
        assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.sl2")));
        assert!(tab.source_slots.is_none());
        // The live save's reading no longer fills the source side.
        tab.finish_read(true, None, slots("save", "ER0000.sl2"));
        assert!(tab.source_slots.is_none());
        tab.finish_read(
            false,
            Some(SNAPSHOT.into()),
            slots("snapshot", "ER0000.sl2"),
        );
        assert_eq!(shown(&tab.source_slots), Some(("snapshot", "ER0000.sl2")));

        // Copying from the snapshot rereads only the live save; opening
        // the tab again rereads both.
        assert_eq!(tab.start_reads(true, false), [live_read()]);
        assert!(tab.source_slots.is_some());
        assert_eq!(tab.start_reads(true, true), [live_read(), snapshot_read]);

        // Back to the live save: it is read again for both sides, and the
        // snapshot's read finishing late is dropped.
        tab.source = None;
        assert_eq!(tab.start_reads(false, true), [live_read()]);
        assert!(tab.live_slots.is_none() && tab.source_slots.is_none());
        tab.finish_read(
            false,
            Some(SNAPSHOT.into()),
            slots("snapshot", "ER0000.sl2"),
        );
        assert!(tab.source_slots.is_none());
        tab.finish_read(true, None, slots("save, again", "ER0000.sl2"));
        assert_eq!(shown(&tab.live_slots), Some(("save, again", "ER0000.sl2")));
        assert_eq!(shown(&tab.source_slots), shown(&tab.live_slots));
    }

    #[test]
    fn another_file_of_the_live_save_is_read_on_its_own() {
        let mut tab = CharactersTab {
            source_file: Some("ER0000.co2".into()),
            ..Default::default()
        };
        let co_op_read = CharacterRead {
            live: false,
            snapshot: None,
            file: Some("ER0000.co2".into()),
        };
        assert_eq!(tab.start_reads(true, true), [live_read(), co_op_read]);
        tab.finish_read(true, None, slots("save", "ER0000.sl2"));
        assert!(tab.source_slots.is_none());
        tab.finish_read(false, None, slots("save", "ER0000.co2"));
        assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.sl2")));
        assert_eq!(shown(&tab.source_slots), Some(("save", "ER0000.co2")));
    }
}
