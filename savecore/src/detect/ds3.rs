//! The Dark Souls III PC save (`DS30000.sl2`; Seamless Co-op's
//! `DS30000.co2` is the same), as far as detecting a location and moving
//! characters need it.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`](super::sl2)) of
//! 12 entries: the 10 character slots (`0xC0000` bytes of data each),
//! `USER_DATA010`, then another entry, left alone. `USER_DATA010` is the
//! menu block. Its data, counted from its length field, has the account's
//! SteamID64 at `+0x8`, one in-use flag per slot at `+0x1098` and the
//! slots' load-menu summaries (`0x22A` bytes each) from `+0x10A2`. As in
//! Elden Ring, a summary starts with the character's name, 16 UTF-16 code
//! units at most, and has the level at `+0x22`, the play time in seconds at
//! `+0x26`, the map at `+0x2E` and the place-name ID at `+0x32` (see
//! [`places`]).
//!
//! A slot's data records the owner's SteamID64 too, once, at a place that
//! depends on the data before it (`+0x77E71` from the length field in a
//! real save): a character moved to another account's save gets the new
//! ID.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md` and
//! `other-games-character-transfer.md`). Nothing is copied from another save
//! tool; the key is a published constant (see [`KEY`]).

mod places;

use super::summary::{InUse, Layout, Menu};
use crate::characters::layout::{Container, Encrypted, Level, SaveLayout, u32_at};
use crate::snapshot::PlayTimes;

/// The main save file, and Seamless Co-op's copy of it. The game's backup
/// (`DS30000.sl2.bak`) is another copy.
pub const MAIN_FILES: [&str; 2] = ["DS30000.sl2", "DS30000.co2"];
/// The menu block's entry in the container.
const MENU_ENTRY: usize = 10;
/// The game's save key, as published by Atvaark's BinderTool
/// (<https://github.com/Atvaark/BinderTool>, MIT, `UserDataKeyDs3`). See
/// `docs/adr/0004-dark-souls-save-keys-are-embedded.md`.
const KEY: [u8; 16] = [
    0xFD, 0x46, 0x4D, 0x69, 0x5E, 0x69, 0xA3, 0x9A, 0x10, 0xE3, 0x19, 0xA7, 0xAC, 0xE8, 0xB7, 0xFA,
];
const LAYOUT: Layout = Layout {
    in_use: InUse::Flags(0x1098),
    first: 0x10A2,
    len: 0x22A,
    seconds_played: 0x26,
    place_id: 0x32,
};

/// The whole save, for moving characters. The backups end in `.bak`.
pub(crate) const SAVE: SaveLayout = SaveLayout {
    what: "a Dark Souls III save",
    extensions: &[".sl2", ".co2"],
    container: Container::Encrypted(Encrypted {
        key: KEY,
        menu: MENU_ENTRY,
        slot_entries: &[0],
    }),
    steam_id: Some(0x8),
    summaries: LAYOUT,
    name: Some(0),
    level: Some(Level::U32(0x22)),
    place: |summary| places::name(u32_at(summary, LAYOUT.place_id)),
};

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` holds the [`play_times`] of the same file in the game's
/// previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Dark Souls III save, a menu
/// block that doesn't decrypt, no clear character, or a place the game's
/// text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    let menu = read_menu(current)?;
    let index = menu.played(previous)?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Dark Souls III save whose menu
/// block decrypts.
fn read_menu(bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&SAVE.menu(bytes)?)
}

/// The play times the game's next snapshot compares with this file's (see
/// [`PlayTimes`]), when `bytes` is a Dark Souls III save whose menu
/// block decrypts.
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

    /// The account [`save`]'s saves belong to: the test fixtures' account.
    pub const ME: u64 = 76_561_198_000_000_000;
    /// Where a fake slot's data, from its length field, records the owner's
    /// SteamID64: at an odd offset, as in real saves.
    pub const ID_IN_SLOT: usize = 0x11;
    /// The size of a fake slot's data. A real one's is `0xC0000` bytes.
    const SLOT_DATA_LEN: u32 = 0x2C;

    /// The key as BinderTool publishes it, written out apart from
    /// [`KEY`](super::KEY), so the tests check it.
    pub fn key() -> [u8; 16] {
        let key = hex::decode("FD464D695E69A39A10E319A7ACE8B7FA").unwrap();
        key.try_into().unwrap()
    }

    /// [`account_save`] of [`ME`].
    pub fn save(characters: &[Character]) -> Vec<u8> {
        account_save(ME, characters)
    }

    /// [`save`], encrypted with `key`.
    pub fn save_with_key(characters: &[Character], key: &[u8; 16]) -> Vec<u8> {
        build(ME, characters, key)
    }

    /// A save of account `steam_id64` with `characters`, encrypted with
    /// [`key`].
    pub fn account_save(steam_id64: u64, characters: &[Character]) -> Vec<u8> {
        build(steam_id64, characters, &key())
    }

    /// A save holding just what [`super::SAVE`] reads, each entry with its
    /// own IV. The offsets are written out rather than taken from
    /// [`LAYOUT`](super::LAYOUT), so the tests check the layout too: they're
    /// the ones read from real saves (see the module docs). A character's
    /// slot data is its play time, then the ID at [`ID_IN_SLOT`], so copies
    /// can be told apart.
    fn build(steam_id64: u64, characters: &[Character], key: &[u8; 16]) -> Vec<u8> {
        let mut slots = vec![slot_data(0, 0); 10];
        let mut menu = vec![0u8; 4 + 0x6_0000];
        let mut put = |at: usize, value: &[u8]| menu[at..at + value.len()].copy_from_slice(value);
        put(0, &0x6_0000u32.to_le_bytes());
        put(0x8, &steam_id64.to_le_bytes());
        for character in characters {
            slots[character.slot] = slot_data(character.seconds_played, steam_id64);
            let summary = 0x10A2 + character.slot * 0x22A;
            put(0x1098 + character.slot, &[1]);
            let name: Vec<u8> = character
                .name
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            put(summary, &name);
            put(summary + 0x22, &character.level.to_le_bytes());
            put(summary + 0x26, &character.seconds_played.to_le_bytes());
            put(summary + 0x32, &character.place_id.to_le_bytes());
            // The summary's last byte, to check the whole summary moves.
            put(summary + 0x229, &[character.slot as u8 + 1]);
        }
        // The entry after the menu block: 4 bytes of data, 48 in all.
        let last = 0u32.to_le_bytes().to_vec();
        let entries: Vec<_> = slots
            .iter()
            .chain([&menu, &last])
            .enumerate()
            .map(|(index, data)| sl2::seal(data, key, &[index as u8 + 1; 16]))
            .collect();
        sl2::fake::container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }

    /// A fake slot's data, from its length field.
    fn slot_data(seconds_played: u32, steam_id64: u64) -> Vec<u8> {
        let mut data = vec![0u8; 4 + SLOT_DATA_LEN as usize];
        data[..4].copy_from_slice(&SLOT_DATA_LEN.to_le_bytes());
        data[4..8].copy_from_slice(&seconds_played.to_le_bytes());
        data[ID_IN_SLOT..ID_IN_SLOT + 8].copy_from_slice(&steam_id64.to_le_bytes());
        data
    }

    /// Slot `slot`'s data in `save`, from its length field.
    pub fn slot(save: &[u8], slot: usize) -> Vec<u8> {
        sl2::decrypt(sl2::entry(save, slot).unwrap(), &key()).unwrap()
    }

    /// `save` with slot `slot`'s data edited by `edit`, and encrypted again
    /// with its own IV.
    pub fn edit_slot(save: &[u8], slot: usize, edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        sl2::fake::edit_entry(save, slot, &key(), edit)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{self, Character, save, save_with_key};
    use super::*;
    use crate::detect::{ds1r, sekiro, sl2};

    /// [`super::detect_location`], given the previous file itself.
    fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
        super::detect_location(current, previous.and_then(play_times).as_ref())
    }

    fn two(seconds: [u32; 2]) -> Vec<u8> {
        save(&[
            Character {
                slot: 0,
                seconds_played: seconds[0],
                place_id: 5100,
                ..Default::default()
            },
            Character {
                slot: 9,
                seconds_played: seconds[1],
                place_id: 4005,
                ..Default::default()
            },
        ])
    }

    fn one(place_id: u32, key: &[u8; 16]) -> Vec<u8> {
        let character = Character {
            slot: 2,
            seconds_played: 60,
            place_id,
            ..Default::default()
        };
        save_with_key(&[character], key)
    }

    /// The fake's menu block ends where its last entry, 48 bytes, starts.
    fn menu_end(save: &[u8]) -> usize {
        save.len() - 48
    }

    fn damaged(mut save: Vec<u8>) -> Vec<u8> {
        let at = menu_end(&save) - 1;
        save[at] ^= 1;
        save
    }

    #[test]
    fn the_played_character_s_place_is_named_with_the_game_s_text() {
        // Play times past 16 bits, so reading them 2 bytes early would
        // order them differently.
        let before = two([149_461, 60_000]);
        // No previous snapshot: the most played character.
        assert_eq!(
            detect_location(&before, None).as_deref(),
            Some("The Ringed City")
        );
        // The last slot was played since.
        let after = two([149_461, 60_100]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Firelink Shrine")
        );
        // A previous save that doesn't decrypt is no previous save.
        assert_eq!(
            detect_location(&after, Some(&damaged(before))).as_deref(),
            Some("The Ringed City")
        );
    }

    #[test]
    fn doubt_gives_no_location() {
        let saved = one(4005, &KEY);
        assert_eq!(
            detect_location(&saved, None).as_deref(),
            Some("Firelink Shrine")
        );
        // A place the game's text doesn't name, or no characters.
        assert_eq!(detect_location(&one(99_999, &KEY), None), None);
        assert_eq!(detect_location(&save(&[]), None), None);
        // Another key, a damaged menu block, a file cut short in it.
        assert_eq!(detect_location(&one(4005, b"0123456789abcdef"), None), None);
        assert_eq!(detect_location(&damaged(saved.clone()), None), None);
        assert_eq!(detect_location(&saved[..menu_end(&saved) - 1], None), None);
        // Not a Dark Souls III save at all.
        assert_eq!(detect_location(b"", None), None);
        assert_eq!(detect_location(&sekiro::fake::save(&[]), None), None);
    }

    const FRIEND: u64 = 76_561_198_000_000_777;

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

    /// A character at Firelink Shrine, and one in the Ringed City.
    fn knight_and_sorcerer() -> Vec<u8> {
        save(&[
            character(0, "Knight", 88, 3_725, 4005),
            character(3, "Sorcerer", 120, 149_461, 5100),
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
        let info = SAVE.read(&knight_and_sorcerer()).unwrap();
        assert_eq!(info.steam_id64, Some(fake::ME));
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
        let knight = (
            true,
            Some("Knight"),
            Some(88),
            3_725,
            Some("Firelink Shrine"),
            true,
        );
        assert_eq!(slots[0], knight);
        let sorcerer = (
            true,
            Some("Sorcerer"),
            Some(120),
            149_461,
            Some("The Ringed City"),
            true,
        );
        assert_eq!(slots[3], sorcerer);
        assert_eq!(slots[1], (false, None, Some(0), 0, None, true));
        let damaged = damage(&knight_and_sorcerer(), 3);
        assert!(!SAVE.read(&damaged).unwrap().slots[3].checksum_ok);
    }

    #[test]
    fn copies_a_character_into_another_slot() {
        let source = knight_and_sorcerer();
        let original = save(&[character(1, "Thief", 5, 100, 4005)]);
        let mut target = original.clone();
        let report = SAVE.copy_character(&source, 3, &mut target, 5).unwrap();
        assert_eq!(report.name.as_deref(), Some("Sorcerer"));
        assert_eq!(report.replaced, None);
        assert_eq!(report.steam_id_changed, None);

        // Within the account, the slot's entry moves as it is, still
        // encrypted.
        assert_eq!(entry(&target, 5), entry(&source, 3));
        let info = SAVE.read(&target).unwrap();
        assert!(info.slots.iter().all(|slot| slot.checksum_ok));
        let copied = &info.slots[5];
        assert_eq!(
            (copied.name.as_deref(), copied.level, copied.place),
            (Some("Sorcerer"), Some(120), Some("The Ringed City"))
        );
        // The menu block changes only in the slot's summary and flag, and
        // keeps its IV.
        let summary = |slot: usize| 0x10A2 + slot * 0x22A..0x10A2 + (slot + 1) * 0x22A;
        let mut expected = menu(&original);
        expected[summary(5)].copy_from_slice(&menu(&source)[summary(3)]);
        expected[0x1098 + 5] = 1;
        assert_eq!(menu(&target), expected);
        assert_eq!(sl2::iv(entry(&target, 10)), sl2::iv(entry(&original, 10)));
        assert_eq!(sl2::fake::changed_entries(&original, &target), [5, 10]);
    }

    #[test]
    fn moving_to_another_account_rewrites_the_id_in_the_slot() {
        let source = fake::account_save(FRIEND, &[character(2, "Pyromancer", 30, 500, 4005)]);
        let original = save(&[]);
        let mut target = original.clone();
        let report = SAVE.copy_character(&source, 2, &mut target, 0).unwrap();
        assert_eq!(report.steam_id_changed, Some((FRIEND, fake::ME)));
        assert_eq!(report.steam_id_occurrences, 1);
        // The source's data with the ID replaced, encrypted again with the
        // source entry's IV.
        let mut expected = fake::slot(&source, 2);
        expected[fake::ID_IN_SLOT..fake::ID_IN_SLOT + 8].copy_from_slice(&fake::ME.to_le_bytes());
        assert_eq!(fake::slot(&target, 0), expected);
        assert_eq!(sl2::iv(entry(&target, 0)), sl2::iv(entry(&source, 2)));
        let info = SAVE.read(&target).unwrap();
        assert_eq!(info.steam_id64, Some(fake::ME));
        assert!(info.slots[0].active && info.slots[0].checksum_ok);
        assert_eq!(sl2::fake::changed_entries(&original, &target), [0, 10]);

        // Without the ID in its data, a character can't be moved safely.
        let anonymous = fake::edit_slot(&source, 2, |data| {
            data[fake::ID_IN_SLOT..fake::ID_IN_SLOT + 8].fill(0)
        });
        let mut target = original.clone();
        let error = SAVE
            .copy_character(&anonymous, 2, &mut target, 0)
            .unwrap_err();
        assert!(error.to_string().contains("account's ID"), "{error}");
        assert_eq!(target, original);
    }

    #[test]
    fn refuses_empty_damaged_or_undecryptable_slots_and_menu_blocks() {
        let good = knight_and_sorcerer();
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
        assert!(copy(&damage(&good, 0), 0, &good, 1).contains("slot 1 of the source save fails"));
        let damaged_menu = damage(&good, 10);
        assert!(copy(&damaged_menu, 0, &good, 1).contains("source save's menu block"));
        assert!(copy(&good, 0, &damaged_menu, 1).contains("your save's menu block"));
        let error = SAVE.read(&damaged_menu).unwrap_err().to_string();
        assert!(error.contains("menu block fails its checksum"), "{error}");

        // Another account's slot that matches its MD5 but doesn't decrypt,
        // so its ID can't be rewritten.
        let friend = fake::account_save(FRIEND, &[character(0, "Guest", 9, 60, 4005)]);
        let mut entries: Vec<_> = (0..12)
            .map(|index| entry(&friend, index).to_vec())
            .collect();
        entries[0] = sl2::seal(&fake::slot(&friend, 0), b"0123456789abcdef", &[1; 16]);
        let undecryptable =
            sl2::fake::container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert!(
            copy(&undecryptable, 0, &good, 1).contains("slot 1 of the source save doesn't decrypt")
        );

        // Not a Dark Souls III save: Dark Souls Remastered's, with its own
        // key, or one cut short.
        let error = SAVE.read(&ds1r::fake::save(&[])).unwrap_err().to_string();
        assert!(error.contains("not a Dark Souls III save"), "{error}");
        assert!(SAVE.read(&good[..menu_end(&good) - 1]).is_err());
    }
}
