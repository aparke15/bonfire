//! The Dark Souls Remastered PC save (`DRAKS0005.sl2`), as far as detecting
//! a location and moving characters need it.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`](super::sl2)) of 11 entries:
//! the 10 character slots (`0x60000` bytes of data each), then
//! `USER_DATA010`, the menu block. Its data, counted from its length field,
//! has one in-use flag per slot at `+0xB4` and the slots' load-menu
//! summaries (`0x190` bytes each) from `+0xC4`. A summary starts with the
//! character's name, 16 UTF-16 code units at most, as Elden Ring's does,
//! and has the level at `+0x24` and Elden Ring's other fields 2 bytes later:
//! the play time in seconds at `+0x28`, the map at `+0x30` and the
//! place-name ID at `+0x34` (see [`places`]). A place can be on a map named
//! for another area (Darkroot Basin is on `m16_00`), so the name comes from
//! the place ID alone.
//!
//! The file records no account, in the menu block or a slot: a character
//! moves between accounts' saves as it is.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md` and
//! `other-games-character-transfer.md`). Nothing is copied from another save
//! tool; the key is a published constant (see [`KEY`]).

mod places;

use super::summary::{InUse, Layout, Menu};
use crate::characters::layout::{Container, Encrypted, Level, SaveLayout, u32_at};
use crate::snapshot::PlayTimes;

/// The main save file. The game's backup (`DRAKS0005.sl2.bak`) is another
/// copy.
pub const MAIN_FILES: [&str; 1] = ["DRAKS0005.sl2"];
/// The menu block's entry in the container.
const MENU_ENTRY: usize = 10;
/// The game's save key, as published by mi5hmash's SL2Bonfire
/// (<https://github.com/mi5hmash/SL2Bonfire>, MIT, in its Dark Souls
/// Remastered profile). See
/// `docs/adr/0004-dark-souls-save-keys-are-embedded.md`.
const KEY: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54, 0x32, 0x10,
];
const LAYOUT: Layout = Layout {
    in_use: InUse::Flags(0xB4),
    first: 0xC4,
    len: 0x190,
    seconds_played: 0x28,
    place_id: 0x34,
};

/// The whole save, for moving characters. Only the main file holds them;
/// the backup ends in `.sl2.bak`.
pub(crate) const SAVE: SaveLayout = SaveLayout {
    what: "a Dark Souls Remastered save",
    extensions: &[".sl2"],
    container: Container::Encrypted(Encrypted {
        key: KEY,
        menu: MENU_ENTRY,
        slot_entries: &[0],
    }),
    steam_id: None,
    summaries: LAYOUT,
    name: Some(0),
    level: Some(Level::U32(0x24)),
    place: |summary| places::name(u32_at(summary, LAYOUT.place_id)),
};

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` holds the [`play_times`] of the same file in the game's
/// previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Dark Souls Remastered save, a
/// menu block that doesn't decrypt, no clear character, or a place the
/// game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    let menu = read_menu(current)?;
    let index = menu.played(previous)?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Dark Souls Remastered save whose
/// menu block decrypts.
fn read_menu(bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&SAVE.menu(bytes)?)
}

/// The play times the game's next snapshot compares with this file's (see
/// [`PlayTimes`]), when `bytes` is a Dark Souls Remastered save whose
/// menu block decrypts.
pub fn play_times(bytes: &[u8]) -> Option<PlayTimes> {
    read_menu(bytes).map(|menu| menu.recorded())
}

#[cfg(test)]
pub(crate) mod fake {
    use crate::detect::sl2;

    /// A character in a fake save: its slot, play time and place, and the
    /// name and level the load menu shows.
    #[derive(Default)]
    pub struct Character {
        pub slot: usize,
        pub seconds_played: u32,
        pub place_id: u32,
        pub name: &'static str,
        pub level: u32,
    }

    /// The key as SL2Bonfire publishes it, written out apart from [`KEY`](super::KEY),
    /// so the tests check it.
    pub fn key() -> [u8; 16] {
        let key = hex::decode("0123456789ABCDEFFEDCBA9876543210").unwrap();
        key.try_into().unwrap()
    }

    /// A save with `characters`, encrypted with [`key`].
    pub fn save(characters: &[Character]) -> Vec<u8> {
        save_with_key(characters, &key())
    }

    /// A save with `characters`, holding just what [`super::SAVE`] reads,
    /// each entry with its own IV. The offsets are written out rather than
    /// taken from [`LAYOUT`](super::LAYOUT), so the tests check the layout too: they're the
    /// ones read from real saves (see the module docs). A slot's data is
    /// `SLOT_DATA_LEN` bytes rather than `0x60000`, starting with the
    /// character's play time, so copies can be told apart.
    pub fn save_with_key(characters: &[Character], key: &[u8; 16]) -> Vec<u8> {
        let mut slots = vec![slot_data(0); 10];
        let mut menu = vec![0u8; 4 + 0x6_0000];
        let mut put = |at: usize, value: &[u8]| menu[at..at + value.len()].copy_from_slice(value);
        put(0, &0x6_0000u32.to_le_bytes());
        for character in characters {
            slots[character.slot] = slot_data(character.seconds_played);
            let summary = 0xC4 + character.slot * 0x190;
            put(0xB4 + character.slot, &[1]);
            let name: Vec<u8> = character
                .name
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            put(summary, &name);
            put(summary + 0x24, &character.level.to_le_bytes());
            put(summary + 0x28, &character.seconds_played.to_le_bytes());
            put(summary + 0x34, &character.place_id.to_le_bytes());
            // The summary's last byte, to check the whole summary moves.
            put(summary + 0x18F, &[character.slot as u8 + 1]);
        }
        let entries: Vec<_> = slots
            .iter()
            .chain([&menu])
            .enumerate()
            .map(|(index, data)| sl2::seal(data, key, &[index as u8 + 1; 16]))
            .collect();
        sl2::fake::container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }

    /// The size of a fake slot's data.
    pub const SLOT_DATA_LEN: u32 = 0x1C;

    /// A fake slot's data, from its length field: `seconds_played`, then 0s.
    fn slot_data(seconds_played: u32) -> Vec<u8> {
        let mut data = vec![0u8; 4 + SLOT_DATA_LEN as usize];
        data[..4].copy_from_slice(&SLOT_DATA_LEN.to_le_bytes());
        data[4..8].copy_from_slice(&seconds_played.to_le_bytes());
        data
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{self, Character, save, save_with_key};
    use super::*;
    use crate::detect::{ds3, sl2};

    /// [`super::detect_location`], given the previous file itself.
    fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
        super::detect_location(current, previous.and_then(play_times).as_ref())
    }

    /// Three characters, as on the route seen in real snapshots: a new one
    /// in the Northern Undead Asylum, one in the Undead Burg, and the most
    /// played in Darkroot Basin. Their play times pass 16 bits, so reading
    /// them 2 bytes early (at Elden Ring's offset) would order them
    /// differently.
    fn three(seconds: [u32; 3]) -> Vec<u8> {
        let places = [1810, 1010, 1201];
        let characters: Vec<_> = [0, 3, 5]
            .into_iter()
            .zip(seconds)
            .zip(places)
            .map(|((slot, seconds_played), place_id)| Character {
                slot,
                seconds_played,
                place_id,
                ..Default::default()
            })
            .collect();
        save(&characters)
    }

    /// The fake's menu block is its last entry.
    fn damaged(mut save: Vec<u8>) -> Vec<u8> {
        let last = save.len() - 1;
        save[last] ^= 1;
        save
    }

    #[test]
    fn the_played_character_s_place_is_named_with_the_game_s_text() {
        let before = three([0, 60_000, 187_132]);
        // No previous snapshot: the most played character.
        assert_eq!(
            detect_location(&before, None).as_deref(),
            Some("Darkroot Basin")
        );
        // The new character was played since, then the second.
        let after = three([60, 60_000, 187_132]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Northern Undead Asylum")
        );
        assert_eq!(
            detect_location(&three([60, 60_100, 187_132]), Some(&after)).as_deref(),
            Some("Undead Burg")
        );
        // A previous save that doesn't decrypt is no previous save.
        assert_eq!(
            detect_location(&after, Some(&damaged(before))).as_deref(),
            Some("Darkroot Basin")
        );
    }

    #[test]
    fn doubt_gives_no_location() {
        let one = |place_id, key: &[u8; 16]| {
            let character = Character {
                slot: 1,
                seconds_played: 60,
                place_id,
                ..Default::default()
            };
            save_with_key(&[character], key)
        };
        let saved = one(1020, &KEY);
        assert_eq!(
            detect_location(&saved, None).as_deref(),
            Some("Firelink Shrine")
        );
        // A place the game's text doesn't name, or no characters.
        assert_eq!(detect_location(&one(99_999, &KEY), None), None);
        assert_eq!(detect_location(&save(&[]), None), None);
        // Another key, a damaged menu block, a file cut short in it.
        assert_eq!(detect_location(&one(1020, b"0123456789abcdef"), None), None);
        assert_eq!(detect_location(&damaged(saved.clone()), None), None);
        assert_eq!(detect_location(&saved[..saved.len() - 1], None), None);
        // Another game's save: Dark Souls III's, with its own key.
        assert_eq!(detect_location(b"", None), None);
        assert_eq!(detect_location(&ds3::fake::save(&[]), None), None);
    }

    fn character(
        slot: usize,
        name: &'static str,
        level: u32,
        seconds_played: u32,
        place_id: u32,
    ) -> Character {
        Character {
            slot,
            seconds_played,
            place_id,
            name,
            level,
        }
    }

    /// A character in the Undead Burg, and one in Darkroot Basin.
    fn two() -> Vec<u8> {
        save(&[
            character(0, "Knight", 21, 3_725, 1010),
            character(3, "Cleric", 40, 60_000, 1201),
        ])
    }

    fn entry(save: &[u8], index: usize) -> &[u8] {
        sl2::entry(save, index).unwrap()
    }

    fn menu(save: &[u8]) -> Vec<u8> {
        SAVE.menu(save).unwrap().into_owned()
    }

    /// `save` with a byte of entry `index` flipped, so it fails its MD5.
    fn damage(save: &[u8], index: usize) -> Vec<u8> {
        let mut save = save.to_vec();
        let at = sl2::entry_range(&save, index).unwrap().start + 0x30;
        save[at] ^= 1;
        save
    }

    #[test]
    fn reads_the_slots_for_moving_characters() {
        let info = SAVE.read(&two()).unwrap();
        // The save records no account.
        assert_eq!(info.steam_id64, None);
        let slots: Vec<_> = info
            .slots
            .iter()
            .map(|slot| {
                (
                    slot.active,
                    slot.name.as_deref(),
                    slot.level,
                    slot.seconds_played,
                    slot.place,
                    slot.checksum_ok,
                )
            })
            .collect();
        assert_eq!(
            slots[0],
            (
                true,
                Some("Knight"),
                Some(21),
                3_725,
                Some("Undead Burg"),
                true
            )
        );
        assert_eq!(
            slots[3],
            (
                true,
                Some("Cleric"),
                Some(40),
                60_000,
                Some("Darkroot Basin"),
                true
            )
        );
        assert_eq!(slots[1], (false, None, Some(0), 0, None, true));
        assert!(!SAVE.read(&damage(&two(), 3)).unwrap().slots[3].checksum_ok);
    }

    #[test]
    fn copies_a_character_into_another_slot() {
        let source = two();
        let original = save(&[character(1, "Thief", 5, 100, 1810)]);
        let mut target = original.clone();
        let report = SAVE.copy_character(&source, 3, &mut target, 5).unwrap();
        assert_eq!(report.name.as_deref(), Some("Cleric"));
        assert_eq!(report.replaced, None);
        assert_eq!(report.steam_id_changed, None);

        // The slot's entry moves as it is, still encrypted.
        assert_eq!(entry(&target, 5), entry(&source, 3));
        let info = SAVE.read(&target).unwrap();
        assert!(info.slots.iter().all(|slot| slot.checksum_ok));
        let copied = &info.slots[5];
        assert_eq!(
            (copied.name.as_deref(), copied.level, copied.place),
            (Some("Cleric"), Some(40), Some("Darkroot Basin"))
        );
        // The menu block changes only in the slot's summary and flag, and
        // keeps its IV.
        let summary = |slot: usize| 0xC4 + slot * 0x190..0xC4 + (slot + 1) * 0x190;
        let mut expected = menu(&original);
        expected[summary(5)].copy_from_slice(&menu(&source)[summary(3)]);
        expected[0xB4 + 5] = 1;
        assert_eq!(menu(&target), expected);
        assert_eq!(sl2::iv(entry(&target, 10)), sl2::iv(entry(&original, 10)));
        // Nothing else changes: the other slots, the container's headers.
        assert_eq!(sl2::fake::changed_entries(&original, &target), [5, 10]);
    }

    #[test]
    fn copying_a_character_onto_itself_changes_nothing() {
        // Its summary and flag are there already, so the menu block,
        // encrypted again with its own IV, comes out as it was.
        let source = two();
        let mut target = source.clone();
        let report = SAVE.copy_character(&source, 3, &mut target, 3).unwrap();
        assert_eq!(report.replaced.as_deref(), Some("Cleric"));
        assert_eq!(target, source);
    }

    #[test]
    fn refuses_empty_damaged_or_mismatched_slots_and_menu_blocks() {
        let good = two();
        let copy = |source: &[u8], from: usize, target: &[u8], to: usize| {
            let mut written = target.to_vec();
            let error = SAVE
                .copy_character(source, from, &mut written, to)
                .unwrap_err()
                .to_string();
            // Nothing was written.
            assert_eq!(written, target);
            error
        };
        assert!(copy(&good, 4, &good, 1).contains("slot 5 of the source save is empty"));
        assert!(copy(&good, 0, &good, 10).contains("slot 11 doesn't exist"));
        assert!(copy(&damage(&good, 0), 0, &good, 1).contains("slot 1 of the source save fails"));
        // A summary from a damaged menu block can't be trusted, and copying
        // into one would give it a new, matching MD5.
        let damaged_menu = damage(&good, 10);
        assert!(copy(&damaged_menu, 0, &good, 1).contains("source save's menu block"));
        assert!(copy(&good, 0, &damaged_menu, 1).contains("your save's menu block"));
        let error = SAVE.read(&damaged_menu).unwrap_err().to_string();
        assert!(error.contains("menu block fails its checksum"), "{error}");

        // A slot whose entry isn't the size of the target's slots.
        let mut entries: Vec<_> = (0..11).map(|index| entry(&good, index).to_vec()).collect();
        let mut bigger = vec![0u8; 4 + 0x2C];
        bigger[..4].copy_from_slice(&0x2Cu32.to_le_bytes());
        entries[0] = sl2::seal(&bigger, &fake::key(), &[1; 16]);
        let resized = sl2::fake::container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert!(copy(&resized, 0, &good, 1).contains("isn't the size of your save's slots"));

        // Not a Dark Souls Remastered save: Dark Souls III's, with its own
        // key, or one cut short.
        let error = SAVE.read(&ds3::fake::save(&[])).unwrap_err().to_string();
        assert!(
            error.contains("not a Dark Souls Remastered save"),
            "{error}"
        );
        assert!(SAVE.read(&good[..good.len() - 1]).is_err());
    }
}
