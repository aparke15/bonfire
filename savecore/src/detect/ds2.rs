//! The Dark Souls II PC saves, as far as detecting a location needs them:
//! the original release's `DARKSII0000.sl2` and Scholar of the First Sin's
//! `DS2SOFS0000.sl2`. Both releases lay them out alike, and only the save
//! key differs.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`]) of 23 entries.
//! The first, `USER_DATA000`, holds the load-menu summaries: its data,
//! counted from its length field, has one per slot (`0x1F0` bytes each) from
//! `+0x50A`, each starting with the character's name. A summary has the play
//! time in seconds at `+0x42` and the map ID at `+0x46`, a decimal map
//! number (10040000 is `m10_04_00_00`) that also keys the game's map names
//! (see [`places`]). No in-use flag is known, so a slot with a map is taken
//! to be in use. The block holds no SteamID.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md`). Nothing is copied from
//! another save tool; the keys are published constants (see [`KEY`] and
//! [`SOTFS_KEY`]).

mod places;

use super::{
    sl2,
    summary::{InUse, Layout, Menu},
};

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
    in_use: InUse::HasPlace,
    first: 0x50A,
    len: 0x1F0,
    seconds_played: 0x42,
    place_id: 0x46,
};

/// Where the character being played is (see [`Menu::played`]) in the
/// original release's main save file `current`, named with the game's own
/// text ([`places`]). `previous` is the same file from the game's previous
/// snapshot, if any. `None` on any doubt: a file that isn't this release's
/// save, a menu block that doesn't decrypt, no clear character, or a place
/// the game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    detect(&KEY, current, previous)
}

/// [`detect_location`] for Scholar of the First Sin.
pub fn detect_sotfs_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    detect(&SOTFS_KEY, current, previous)
}

fn detect(key: &[u8; 16], current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    let menu = read_menu(key, current)?;
    let previous = previous.and_then(|previous| read_menu(key, previous));
    let index = menu.played(previous.as_ref())?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a save whose menu block decrypts
/// with `key`.
fn read_menu(key: &[u8; 16], bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&sl2::decrypt(sl2::entry(bytes, MENU_ENTRY)?, key)?)
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// A character in a fake save: its slot, play time and place.
    pub struct Character {
        pub slot: usize,
        pub seconds_played: u32,
        pub place_id: u32,
    }

    /// The keys as BinderTool and SL2Bonfire publish them, written out apart
    /// from [`KEY`] and [`SOTFS_KEY`] so the tests check them.
    pub const ORIGINAL: &str = "B7FD463E4A9C1102DF1739E5F3B2A50F";
    pub const SOTFS: &str = "599F9B699640A55236EE2D70835EC744";

    /// A save with `characters`, holding just what [`read_menu`] reads,
    /// encrypted with `key` (in hex). The offsets are written out rather
    /// than taken from [`LAYOUT`], so the tests check the layout too:
    /// they're the ones read from real saves (see the module docs).
    pub fn save(key: &str, characters: &[Character]) -> Vec<u8> {
        let mut data = vec![0u8; 4 + 0x1A84];
        let mut put = |at: usize, value: &[u8]| data[at..at + value.len()].copy_from_slice(value);
        put(0, &0x1A84u32.to_le_bytes());
        for character in characters {
            let summary = 0x50A + character.slot * 0x1F0;
            put(summary + 0x42, &character.seconds_played.to_le_bytes());
            put(summary + 0x46, &character.place_id.to_le_bytes());
        }
        let key = hex::decode(key).unwrap().try_into().unwrap();
        sl2::fake::save(23, 0, &data, &key)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Character, ORIGINAL, SOTFS, save};
    use super::*;
    use crate::detect::ds3;

    fn character(slot: usize, seconds_played: u32, place_id: u32) -> Character {
        Character {
            slot,
            seconds_played,
            place_id,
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
    fn a_slot_without_a_map_is_not_in_use() {
        // Play time but no map: not a character the load menu lists, even
        // though it has the most play time.
        let saved = save(
            ORIGINAL,
            &[character(0, 100, 10_040_000), character(2, 999_999, 0)],
        );
        assert_eq!(detect_location(&saved, None).as_deref(), Some("Majula"));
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
}
