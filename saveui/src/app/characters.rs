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

/// One read of character slots for the tab: `file` (`None` is the main one)
/// of the live save (`live`), or of the source, `snapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CharacterRead {
    pub live: bool,
    pub snapshot: Option<String>,
    pub file: Option<String>,
}

impl CharactersTab {
    /// Starts reading the live side (`live`) and the source side
    /// (`source`): clears what the reads will replace, and returns them.
    /// A copy within the live save stays in one file, so one read of that
    /// file then fills both sides, whichever was asked for.
    pub(super) fn start_reads(&mut self, live: bool, source: bool) -> Vec<CharacterRead> {
        let shared = self.source.is_none();
        let read_live = live || (source && shared);
        let read_source = source && !shared;
        let mut reads = Vec::new();
        if read_live {
            if shared {
                self.live_file = self.source_file.clone();
            } else if read_source {
                // Until the source's file is known.
                self.live_file = None;
            }
            reads.push(self.start_live_read());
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

    /// Agreeing to replace a character holds only for the slots on show.
    fn start_live_read(&mut self) -> CharacterRead {
        self.live_slots = None;
        self.replace = false;
        CharacterRead {
            live: true,
            snapshot: None,
            file: self.live_file.clone(),
        }
    }

    /// Takes a finished read; one the tab no longer asks for is dropped.
    /// Returns the read to do next, when the live side has to change to the
    /// source's file.
    pub(super) fn finish_read(
        &mut self,
        read: CharacterRead,
        result: Result<CharactersResult, String>,
    ) -> Option<CharacterRead> {
        if read.live {
            if read.file != self.live_file {
                return None;
            }
            if self.source.is_none() {
                self.source_slots = Some(result.clone());
            }
            self.live_slots = Some(result);
        } else if read.snapshot == self.source && read.file == self.source_file {
            self.source_slots = Some(result);
        }
        let (Some(Ok(source)), Some(Ok(live))) = (&self.source_slots, &self.live_slots) else {
            return None;
        };
        if same_file(&source.file, &live.file) {
            return None;
        }
        let file = live
            .files
            .iter()
            .find(|file| same_file(file, &source.file))?;
        self.live_file = Some(file.clone());
        Some(self.start_live_read())
    }

    /// The copy the tab describes: into the file whose slots it shows.
    /// `None` until both are read and picked, or when the live save doesn't
    /// have the source's file.
    fn copy_request(&self, game: &str) -> Option<CopyCharacterRequest> {
        let (Some(Ok(source)), Some(Ok(live))) = (&self.source_slots, &self.live_slots) else {
            return None;
        };
        same_file(&source.file, &live.file).then_some(CopyCharacterRequest {
            game_slug: game.to_string(),
            from_snapshot: self.source.clone(),
            from_file: Some(source.file.clone()),
            from_slot: self.from?,
            to_file: Some(live.file.clone()),
            to_slot: self.to?,
            // The core applies the configured Steam account.
            steam_id64: None,
            replace: self.replace,
        })
    }
}

/// Whether two save files have the same name, as the core compares them.
fn same_file(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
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
        if !same_file(&source.file, &live.file) {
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
        let agreed = occupant.is_none() || self.characters.replace;
        let request = self
            .characters
            .copy_request(&game.slug)
            .filter(|_| agreed && !running && !self.jobs.busy());
        let button = ui.add_enabled(request.is_some(), egui::Button::new("Copy character"));
        if let Some(request) = request
            && button.clicked()
        {
            self.jobs.spawn(Job::CopyCharacter(request));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str = "elden-ring/20000101T000000.000Z";

    fn read(snapshot: Option<&str>, file: Option<&str>) -> CharacterRead {
        CharacterRead {
            live: snapshot.is_none(),
            snapshot: snapshot.map(str::to_string),
            file: file.map(str::to_string),
        }
    }

    /// A read of `file` at `location`, which holds `files`.
    fn slots(location: &str, files: &[&str], file: &str) -> Result<CharactersResult, String> {
        Ok(CharactersResult {
            game_slug: "elden-ring".into(),
            snapshot: None,
            location: location.into(),
            files: files.iter().map(|file| file.to_string()).collect(),
            file: file.into(),
            steam_id64: None,
            slots: Vec::new(),
        })
    }

    /// Answers `reads`, and the reads they lead to, from a live save and a
    /// snapshot holding the given files. Returns every read made.
    fn answer(
        tab: &mut CharactersTab,
        mut reads: Vec<CharacterRead>,
        live: &[&str],
        snapshot: &[&str],
    ) -> Vec<CharacterRead> {
        let mut next = 0;
        while let Some(read) = reads.get(next).cloned() {
            let (location, files) = match read.live {
                true => ("save", live),
                false => ("snapshot", snapshot),
            };
            let file = read.file.clone().unwrap_or_else(|| files[0].into());
            reads.extend(tab.finish_read(read, slots(location, files, &file)));
            next += 1;
        }
        reads
    }

    /// Where a side's slots were read, and from which file.
    fn shown(side: &Option<Result<CharactersResult, String>>) -> Option<(&str, &str)> {
        let result = side.as_ref()?.as_ref().ok()?;
        Some((result.location.as_str(), result.file.as_str()))
    }

    /// The live file a copy would write, with everything picked and agreed.
    fn target(tab: &CharactersTab) -> Option<String> {
        tab.copy_request("elden-ring")?.to_file
    }

    const BOTH: &[&str] = &["ER0000.sl2", "ER0000.co2"];

    #[test]
    fn one_read_of_the_live_save_fills_both_sides() {
        let mut tab = CharactersTab::default();
        // Opening the tab, copying within the live save, and picking the
        // live save as the source each read it once, for both sides.
        for (live, source) in [(true, true), (true, false), (false, true)] {
            tab.from = Some(1);
            let reads = tab.start_reads(live, source);
            assert_eq!(reads, [read(None, None)]);
            assert!(tab.live_slots.is_none() && tab.source_slots.is_none());
            assert_eq!(tab.from, None);
            assert_eq!(answer(&mut tab, reads, BOTH, &[]).len(), 1);
            assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.sl2")));
            assert_eq!(shown(&tab.source_slots), shown(&tab.live_slots));
        }
        // Nothing asked for: nothing read, nothing cleared.
        assert_eq!(tab.start_reads(false, false), []);
        assert!(tab.live_slots.is_some() && tab.source_slots.is_some());
    }

    #[test]
    fn a_copy_writes_the_live_file_whose_slots_are_shown() {
        let mut tab = CharactersTab::default();
        let reads = tab.start_reads(true, true);
        answer(&mut tab, reads, BOTH, &[]);
        tab.to = Some(2);
        tab.from = Some(1);
        assert_eq!(target(&tab).as_deref(), Some("ER0000.sl2"));

        // Another file of the live save: both sides change to it, and
        // agreeing to replace the old file's character doesn't carry over.
        tab.replace = true;
        tab.source_file = Some("ER0000.co2".into());
        let reads = tab.start_reads(false, true);
        assert_eq!(reads, [read(None, Some("ER0000.co2"))]);
        assert!(!tab.replace);
        // The first file's read finishing late is dropped.
        tab.finish_read(read(None, None), slots("late", BOTH, "ER0000.sl2"));
        assert!(tab.live_slots.is_none() && tab.source_slots.is_none());
        answer(&mut tab, reads, BOTH, &[]);
        assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.co2")));
        assert_eq!(shown(&tab.source_slots), shown(&tab.live_slots));
        tab.from = Some(1);
        assert_eq!(target(&tab).as_deref(), Some("ER0000.co2"));

        // A snapshot with only the co-op file, then its main file picked
        // from one with both: the live side follows without being asked.
        for (picked, files, file) in [
            (None, &["ER0000.co2"][..], "ER0000.co2"),
            (Some("ER0000.sl2"), BOTH, "ER0000.sl2"),
        ] {
            tab.source = Some(SNAPSHOT.into());
            tab.source_file = picked.map(str::to_string);
            tab.replace = true;
            for live in [true, false] {
                let reads = tab.start_reads(live, true);
                answer(&mut tab, reads, BOTH, files);
                assert_eq!(shown(&tab.source_slots), Some(("snapshot", file)));
                assert_eq!(shown(&tab.live_slots), Some(("save", file)));
                assert!(!tab.replace);
                tab.from = Some(1);
                assert_eq!(target(&tab).as_deref(), Some(file));
            }
        }

        // No such file in the live save: nothing to copy into.
        tab.source_file = Some("ER0000.co2".into());
        let reads = tab.start_reads(true, true);
        answer(&mut tab, reads, &["ER0000.sl2"], BOTH);
        tab.from = Some(1);
        assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.sl2")));
        assert_eq!(target(&tab), None);
    }

    #[test]
    fn a_snapshot_source_is_read_on_its_own_and_switching_back_rereads_the_save() {
        let mut tab = CharactersTab::default();
        let reads = tab.start_reads(true, true);
        answer(&mut tab, reads, BOTH, BOTH);

        tab.source = Some(SNAPSHOT.into());
        let reads = tab.start_reads(false, true);
        assert_eq!(reads, [read(Some(SNAPSHOT), None)]);
        assert_eq!(shown(&tab.live_slots), Some(("save", "ER0000.sl2")));
        // The live save's reading no longer fills the source side.
        tab.finish_read(read(None, None), slots("save", BOTH, "ER0000.sl2"));
        assert!(tab.source_slots.is_none());
        answer(&mut tab, reads, BOTH, BOTH);
        assert_eq!(shown(&tab.source_slots), Some(("snapshot", "ER0000.sl2")));

        // Copying from the snapshot rereads only the live save; opening
        // the tab again rereads both.
        assert_eq!(tab.start_reads(true, false), [read(None, None)]);
        assert!(tab.source_slots.is_some());
        assert_eq!(
            tab.start_reads(true, true),
            [read(None, None), read(Some(SNAPSHOT), None)]
        );

        // Back to the live save: it is read again for both sides, and the
        // snapshot's read finishing late is dropped.
        tab.source = None;
        let reads = tab.start_reads(false, true);
        assert_eq!(reads, [read(None, None)]);
        assert!(tab.live_slots.is_none() && tab.source_slots.is_none());
        tab.finish_read(
            read(Some(SNAPSHOT), None),
            slots("snapshot", BOTH, "ER0000.sl2"),
        );
        assert!(tab.source_slots.is_none());
        answer(&mut tab, reads, BOTH, BOTH);
        assert_eq!(shown(&tab.source_slots), shown(&tab.live_slots));
    }
}
