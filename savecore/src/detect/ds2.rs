//! The Dark Souls II PC saves, as far as detecting a location and moving
//! characters need them: the original release's `DARKSII0000.sl2` and
//! Scholar of the First Sin's `DS2SOFS0000.sl2`. Both releases lay them out
//! alike, and only the save key differs.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`](super::sl2)) of
//! 23 entries. The first, `USER_DATA000`, is the menu block. Its data,
//! counted from its length field, has a load-menu summary per slot (`0x1F0`
//! bytes each) from `+0x506`. A summary starts with the slot's in-use flag,
//! a u16 that's 1 for a slot in use and 0 for an empty one, and has the
//! character's name at `+0x4`, 16 UTF-16 code units at most. Then come the
//! play time in seconds at `+0x46`, the map ID at `+0x4A` (a decimal map
//! number: 10040000 is `m10_04_00_00`, which also keys the game's map
//! names, see [`places`]) and the level at `+0x4E`, a u16. The level is 1
//! on a new character in real saves and grows with play; it hasn't been
//! checked against the level the game shows.
//!
//! Each slot is two entries: slot `i + 1` is `USER_DATA` `1 + i` (`0x1B2BC`
//! bytes of data) and `11 + i` (`0x7A8A8`). The last two entries aren't a
//! slot's and are left alone.
//!
//! The account is recorded only as text in the menu block, outside the
//! summaries, and never in a slot: a character moves between accounts'
//! saves as it is.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md` and
//! `other-games-character-transfer.md`). Nothing is copied from another save
//! tool; the keys are published constants (see [`KEY`] and [`SOTFS_KEY`]).

mod places;

use super::summary::{InUse, Layout, Menu};
use crate::characters::layout::{Container, Encrypted, Level, SaveLayout, u32_at};
use crate::snapshot::PlayTimes;

/// The original release's main save file. The game's backup
/// (`DARKSII0000.sl2.bak`) is another copy.
pub const MAIN_FILES: [&str; 1] = ["DARKSII0000.sl2"];
/// Scholar of the First Sin's main save file.
pub const SOTFS_MAIN_FILES: [&str; 1] = ["DS2SOFS0000.sl2"];
/// The menu block's entry in the container.
const MENU_ENTRY: usize = 0;
/// The original release's save key, as published by Atvaark's BinderTool
/// (<https://github.com/Atvaark/BinderTool>, MIT, `UserDataKeyDs2`). See
/// `docs/adr/0004-dark-souls-save-keys-are-embedded.md`.
const KEY: [u8; 16] = [
    0xB7, 0xFD, 0x46, 0x3E, 0x4A, 0x9C, 0x11, 0x02, 0xDF, 0x17, 0x39, 0xE5, 0xF3, 0xB2, 0xA5, 0x0F,
];
/// Scholar of the First Sin's save key, as published by mi5hmash's
/// SL2Bonfire (<https://github.com/mi5hmash/SL2Bonfire>, MIT, in its Scholar
/// of the First Sin profile). See the ADR above.
const SOTFS_KEY: [u8; 16] = [
    0x59, 0x9F, 0x9B, 0x69, 0x96, 0x40, 0xA5, 0x52, 0x36, 0xEE, 0x2D, 0x70, 0x83, 0x5E, 0xC7, 0x44,
];
const LAYOUT: Layout = Layout {
    in_use: InUse::InSummary(0),
    first: 0x506,
    len: 0x1F0,
    seconds_played: 0x46,
    place_id: 0x4A,
};

/// The original release's whole save, for moving characters. Only the main
/// file holds them; the backup ends in `.sl2.bak`.
pub(crate) const SAVE: SaveLayout = save_layout("a Dark Souls II save", KEY);
/// Scholar of the First Sin's (see [`SAVE`]).
pub(crate) const SOTFS_SAVE: SaveLayout = save_layout("a Scholar of the First Sin save", SOTFS_KEY);

const fn save_layout(what: &'static str, key: [u8; 16]) -> SaveLayout {
    SaveLayout {
        what,
        extensions: &[".sl2"],
        container: Container::Encrypted(Encrypted {
            key,
            menu: MENU_ENTRY,
            slot_entries: &[1, 11],
        }),
        steam_id: None,
        summaries: LAYOUT,
        name: Some(0x4),
        level: Some(Level::U16(0x4E)),
        place: |summary| places::name(u32_at(summary, LAYOUT.place_id)),
    }
}

/// Where the character being played is (see [`Menu::played`]) in the
/// original release's main save file `current`, named with the game's own
/// text ([`places`]). `previous` holds the [`play_times`] of the same file
/// in the game's previous snapshot, if any. `None` on any doubt: a file
/// that isn't this release's save, a menu block that doesn't decrypt, no
/// clear character, or a place the game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    detect(&SAVE, current, previous)
}

/// [`detect_location`] for Scholar of the First Sin.
pub fn detect_sotfs_location(current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    detect(&SOTFS_SAVE, current, previous)
}

fn detect(save: &SaveLayout, current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    let menu = read_menu(save, current)?;
    let index = menu.played(previous)?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The play times the game's next snapshot compares with this file's (see
/// [`PlayTimes`]), when `bytes` is the original release's save whose menu
/// block decrypts.
pub fn play_times(bytes: &[u8]) -> Option<PlayTimes> {
    read_menu(&SAVE, bytes).map(|menu| menu.recorded())
}

/// [`play_times`] for Scholar of the First Sin.
pub fn sotfs_play_times(bytes: &[u8]) -> Option<PlayTimes> {
    read_menu(&SOTFS_SAVE, bytes).map(|menu| menu.recorded())
}

/// The summaries in `bytes`, when it's `save`'s release's save whose menu
/// block decrypts.
fn read_menu(save: &SaveLayout, bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&save.menu(bytes)?)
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
        pub level: u16,
    }

    /// The keys as BinderTool and SL2Bonfire publish them, written out apart
    /// from [`KEY`](super::KEY) and [`SOTFS_KEY`](super::SOTFS_KEY) so the
    /// tests check them.
    pub const ORIGINAL: &str = "B7FD463E4A9C1102DF1739E5F3B2A50F";
    pub const SOTFS: &str = "599F9B699640A55236EE2D70835EC744";
    /// The sizes of a fake slot's two entries' data. A real slot's are
    /// `0x1B2BC` and `0x7A8A8` bytes.
    const SLOT_DATA_LENS: [u32; 2] = [0x1C, 0x2C];

    /// `key`, in hex, as bytes.
    pub fn key(key: &str) -> [u8; 16] {
        hex::decode(key).unwrap().try_into().unwrap()
    }

    /// A save with `characters`, holding just what [`super::SAVE`] reads,
    /// encrypted with `key` (in hex), each entry with its own IV. The
    /// offsets are written out rather than taken from
    /// [`LAYOUT`](super::LAYOUT), so the tests check the layout too: they're
    /// the ones read from real saves (see the module docs). A character's
    /// two slot entries hold its play time and which of the two they are,
    /// so copies can be told apart.
    pub fn save(key: &str, characters: &[Character]) -> Vec<u8> {
        let mut seconds = [0; 10];
        let mut menu = vec![0u8; 4 + 0x1A84];
        let mut put = |at: usize, value: &[u8]| menu[at..at + value.len()].copy_from_slice(value);
        put(0, &0x1A84u32.to_le_bytes());
        for character in characters {
            seconds[character.slot] = character.seconds_played;
            let summary = 0x506 + character.slot * 0x1F0;
            put(summary, &1u16.to_le_bytes());
            let name: Vec<u8> = character
                .name
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            put(summary + 0x4, &name);
            put(summary + 0x46, &character.seconds_played.to_le_bytes());
            put(summary + 0x4A, &character.place_id.to_le_bytes());
            put(summary + 0x4E, &character.level.to_le_bytes());
            // What follows the level in real saves, which a u32 would take
            // in.
            put(summary + 0x50, &[8]);
            // The summary's last byte, to check the whole summary moves.
            put(summary + 0x1EF, &[character.slot as u8 + 1]);
        }
        let slots = SLOT_DATA_LENS.iter().enumerate().flat_map(|(part, &len)| {
            seconds.map(|seconds| {
                let mut data = vec![0u8; 4 + len as usize];
                data[..4].copy_from_slice(&len.to_le_bytes());
                data[4..8].copy_from_slice(&seconds.to_le_bytes());
                data[8] = part as u8 + 1;
                data
            })
        });
        // The two entries after the slots: 4 bytes of data, 48 in all.
        let rest = [0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec()];
        let key = self::key(key);
        let entries: Vec<_> = [menu]
            .into_iter()
            .chain(slots)
            .chain(rest)
            .enumerate()
            .map(|(index, data)| sl2::seal(&data, &key, &[index as u8 + 1; 16]))
            .collect();
        sl2::fake::container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{self, Character, ORIGINAL, SOTFS, save};
    use super::*;
    use crate::detect::{ds3, sl2};
    use std::ops::Range;

    /// [`super::detect_location`], given the previous file itself.
    fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
        super::detect_location(current, previous.and_then(play_times).as_ref())
    }

    /// [`super::detect_sotfs_location`], given the previous file itself.
    fn detect_sotfs_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
        super::detect_sotfs_location(current, previous.and_then(sotfs_play_times).as_ref())
    }

    fn character(slot: usize, seconds_played: u32, place_id: u32) -> Character {
        Character {
            slot,
            seconds_played,
            place_id,
            ..Default::default()
        }
    }

    /// The original release's save as seen in real ones: the main character
    /// in Majula and an unnamed one in Things Betwixt. Their play times pass
    /// 16 bits, so reading them 2 bytes early or late would order them
    /// differently.
    fn two(seconds: [u32; 2]) -> Vec<u8> {
        save(
            ORIGINAL,
            &[
                character(0, seconds[0], 10_040_000),
                character(1, seconds[1], 10_020_000),
            ],
        )
    }

    /// The fake's menu block, its first entry, ends after the 23 entry
    /// headers, its MD5 and IV, and the padded data.
    const MENU_END: usize = 0x40 + 23 * 0x20 + 0x10 + 0x10 + 0x1A90;

    fn damaged(mut save: Vec<u8>) -> Vec<u8> {
        save[MENU_END - 1] ^= 1;
        save
    }

    /// `save`, encrypted with `key`, with slot `slot`'s in-use flag cleared
    /// and the rest of its summary kept, as an empty slot can keep what an
    /// old character left.
    fn with_flag_cleared(save: &[u8], key: &str, slot: usize) -> Vec<u8> {
        sl2::fake::edit_entry(save, 0, &fake::key(key), |menu| {
            menu[0x506 + slot * 0x1F0] = 0;
        })
    }

    #[test]
    fn the_played_character_s_place_is_named_with_the_game_s_text() {
        let before = two([247_627, 60_000]);
        // No previous snapshot: the most played character.
        assert_eq!(detect_location(&before, None).as_deref(), Some("Majula"));
        // The second slot was played since.
        let after = two([247_627, 60_100]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Things Betwixt")
        );
        // A previous save that doesn't decrypt is no previous save.
        assert_eq!(
            detect_location(&after, Some(&damaged(before))).as_deref(),
            Some("Majula")
        );
    }

    #[test]
    fn each_release_reads_its_own_saves_with_its_own_key() {
        let sotfs = save(SOTFS, &[character(0, 192_573, 10_150_000)]);
        assert_eq!(
            detect_sotfs_location(&sotfs, None).as_deref(),
            Some("Aldia's Keep")
        );
        assert_eq!(detect_location(&sotfs, None), None);
        let original = two([247_627, 60_000]);
        assert_eq!(detect_sotfs_location(&original, None), None);
    }

    #[test]
    fn a_slot_is_in_use_by_its_flag() {
        let saved = save(
            ORIGINAL,
            &[character(0, 100, 10_040_000), character(2, 999_999, 0)],
        );
        // In use with no map, and the most played: no place to name.
        assert_eq!(detect_location(&saved, None), None);
        // With its flag cleared, it's not a character the load menu lists,
        // though its summary still has the most play time.
        let cleared = with_flag_cleared(&saved, ORIGINAL, 2);
        assert_eq!(detect_location(&cleared, None).as_deref(), Some("Majula"));
        assert!(!SAVE.read(&cleared).unwrap().slots[2].active);
    }

    #[test]
    fn doubt_gives_no_location() {
        // A place the game's text doesn't name, or no characters.
        let unknown = save(ORIGINAL, &[character(0, 60, 10_999_999)]);
        assert_eq!(detect_location(&unknown, None), None);
        assert_eq!(detect_location(&save(ORIGINAL, &[]), None), None);
        // A damaged menu block, a file cut short in it.
        let saved = two([1, 2]);
        assert_eq!(
            detect_location(&saved, None).as_deref(),
            Some("Things Betwixt")
        );
        assert_eq!(detect_location(&damaged(saved.clone()), None), None);
        assert_eq!(detect_location(&saved[..MENU_END - 1], None), None);
        // Another game's save.
        assert_eq!(detect_location(b"", None), None);
        assert_eq!(detect_location(&ds3::fake::save(&[]), None), None);
    }

    /// Both releases' saves, and their keys.
    const RELEASES: [(&SaveLayout, &str); 2] = [(&SAVE, ORIGINAL), (&SOTFS_SAVE, SOTFS)];

    /// Like a real save: a knight in Majula after 69 hours, at a level past
    /// a byte's, and an unnamed character in Things Betwixt, 22 seconds old.
    fn knight_and_newcomer(key: &str) -> Vec<u8> {
        save(
            key,
            &[
                Character {
                    slot: 0,
                    seconds_played: 247_627,
                    place_id: 10_040_000,
                    name: "Knight",
                    level: 300,
                },
                Character {
                    slot: 3,
                    seconds_played: 22,
                    place_id: 10_020_000,
                    name: "",
                    level: 1,
                },
            ],
        )
    }

    fn entry(save: &[u8], index: usize) -> &[u8] {
        sl2::entry(save, index).unwrap()
    }

    fn menu(layout: &SaveLayout, save: &[u8]) -> Vec<u8> {
        layout.menu(save).unwrap().into_owned()
    }

    fn summary(slot: usize) -> Range<usize> {
        0x506 + slot * 0x1F0..0x506 + (slot + 1) * 0x1F0
    }

    /// `save` with a byte of entry `index` flipped, so it fails its MD5.
    fn damage(save: &[u8], index: usize) -> Vec<u8> {
        let mut save = save.to_vec();
        let at = sl2::entry_range(&save, index).unwrap().start + 0x30;
        save[at] ^= 1;
        save
    }

    #[test]
    fn reads_the_slots_for_moving_characters_in_either_release() {
        for (layout, key) in RELEASES {
            let saved = knight_and_newcomer(key);
            let info = layout.read(&saved).unwrap();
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
            let knight = (
                true,
                Some("Knight"),
                Some(300),
                247_627,
                Some("Majula"),
                true,
            );
            assert_eq!(slots[0], knight, "{key}");
            let newcomer = (true, None, Some(1), 22, Some("Things Betwixt"), true);
            assert_eq!(slots[3], newcomer);
            assert_eq!(slots[1], (false, None, Some(0), 0, None, true));
            // A slot fails its checksum when either of its entries does.
            for entry in [4, 14] {
                assert!(!layout.read(&damage(&saved, entry)).unwrap().slots[3].checksum_ok);
            }
        }
    }

    #[test]
    fn copies_a_character_with_both_its_entries_in_either_release() {
        for (layout, key) in RELEASES {
            let source = knight_and_newcomer(key);
            let thief = Character {
                slot: 1,
                seconds_played: 100,
                place_id: 10_040_000,
                name: "Thief",
                level: 5,
            };
            let original = save(key, &[thief]);
            let mut target = original.clone();
            let report = layout.copy_character(&source, 0, &mut target, 5).unwrap();
            assert_eq!(report.name.as_deref(), Some("Knight"));
            assert_eq!(report.replaced, None);
            assert_eq!(report.steam_id_changed, None);

            // Both of the slot's entries move as they are, still encrypted.
            assert_eq!(entry(&target, 6), entry(&source, 1));
            assert_eq!(entry(&target, 16), entry(&source, 11));
            let info = layout.read(&target).unwrap();
            assert!(info.slots.iter().all(|slot| slot.checksum_ok));
            let copied = &info.slots[5];
            assert_eq!(
                (copied.active, copied.name.as_deref(), copied.level),
                (true, Some("Knight"), Some(300))
            );
            assert_eq!(copied.place, Some("Majula"));
            // The menu block changes only in the slot's summary, flag and
            // all, and keeps its IV.
            let mut expected = menu(layout, &original);
            expected[summary(5)].copy_from_slice(&menu(layout, &source)[summary(0)]);
            assert_eq!(menu(layout, &target), expected);
            assert_eq!(sl2::iv(entry(&target, 0)), sl2::iv(entry(&original, 0)));
            assert_eq!(sl2::fake::changed_entries(&original, &target), [0, 6, 16]);

            // Over a character, which the report names.
            let report = layout.copy_character(&source, 3, &mut target, 1).unwrap();
            assert_eq!(report.replaced.as_deref(), Some("Thief"));
            let replaced = &layout.read(&target).unwrap().slots[1];
            assert_eq!((replaced.name.as_deref(), replaced.level), (None, Some(1)));
        }
    }

    #[test]
    fn refuses_empty_or_damaged_slots_and_menu_blocks() {
        for (layout, key) in RELEASES {
            let good = knight_and_newcomer(key);
            let copy = |source: &[u8], from: usize, target: &[u8], to: usize| {
                let mut written = target.to_vec();
                let error = layout
                    .copy_character(source, from, &mut written, to)
                    .unwrap_err()
                    .to_string();
                // Nothing was written.
                assert_eq!(written, target);
                error
            };
            assert!(copy(&good, 4, &good, 1).contains("slot 5 of the source save is empty"));
            let cleared = with_flag_cleared(&good, key, 3);
            assert!(copy(&cleared, 3, &good, 1).contains("slot 4 of the source save is empty"));
            // Either of the slot's entries damaged.
            for entry in [1, 11] {
                let error = copy(&damage(&good, entry), 0, &good, 2);
                assert!(error.contains("slot 1 of the source save fails"), "{error}");
            }
            let damaged_menu = damage(&good, 0);
            assert!(copy(&damaged_menu, 0, &good, 1).contains("source save's menu block"));
            assert!(copy(&good, 0, &damaged_menu, 1).contains("your save's menu block"));
            assert!(layout.read(&good[..MENU_END - 1]).is_err());
        }

        // The other release's save, with its own key, or another game's.
        let error = SOTFS_SAVE.read(&knight_and_newcomer(ORIGINAL)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not a Scholar of the First Sin save"),
            "{error}"
        );
        let error = SAVE.read(&knight_and_newcomer(SOTFS)).unwrap_err();
        assert!(
            error.to_string().contains("not a Dark Souls II save"),
            "{error}"
        );
        assert!(SAVE.read(&ds3::fake::save(&[])).is_err());
    }
}
