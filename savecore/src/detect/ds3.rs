//! The Dark Souls III PC save (`DS30000.sl2`), as far as detecting a
//! location needs it.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`]) of 12 entries:
//! the 10 character slots, `USER_DATA010`, then another entry, left alone.
//! `USER_DATA010` is the menu block. Its data, counted from its length
//! field, has the account's SteamID64 at `+0x8`, one in-use flag per slot at
//! `+0x1098`, and the slots' load-menu summaries (`0x22A` bytes each) from
//! `+0x10A2`. As in Elden Ring, a summary has the play time in seconds at
//! `+0x26`, the map at `+0x2E` and the place-name ID at `+0x32` (see
//! [`places`]).
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md`). Nothing is copied from
//! another save tool; the key is a published constant (see [`KEY`]).

mod places;

use super::{
    sl2,
    summary::{Layout, Menu},
};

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
    steam_id: 0x8,
    in_use: 0x1098,
    first: 0x10A2,
    len: 0x22A,
    seconds_played: 0x26,
    place_id: 0x32,
};

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` is the same file from the game's previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Dark Souls III save, a menu
/// block that doesn't decrypt, no clear character, or a place the game's
/// text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    let menu = read_menu(current)?;
    let previous = previous.and_then(read_menu);
    let index = menu.played(previous.as_ref())?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Dark Souls III save whose menu
/// block decrypts.
fn read_menu(bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&sl2::decrypt(sl2::entry(bytes, MENU_ENTRY)?, &KEY)?)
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

    /// A save of `steam_id64`'s with `characters`, holding just what
    /// [`read_menu`] reads. The offsets are written out rather than taken
    /// from [`LAYOUT`], so the tests check the layout too: they're the ones
    /// read from real saves (see the module docs).
    pub fn save(steam_id64: u64, characters: &[Character]) -> Vec<u8> {
        save_with_key(steam_id64, characters, &KEY)
    }

    pub fn save_with_key(steam_id64: u64, characters: &[Character], key: &[u8; 16]) -> Vec<u8> {
        let mut data = vec![0u8; 4 + 0x6_0000];
        let mut put = |at: usize, value: &[u8]| data[at..at + value.len()].copy_from_slice(value);
        put(0, &0x6_0000u32.to_le_bytes());
        put(0x8, &steam_id64.to_le_bytes());
        for character in characters {
            let summary = 0x10A2 + character.slot * 0x22A;
            put(0x1098 + character.slot, &[1]);
            put(summary + 0x26, &character.seconds_played.to_le_bytes());
            put(summary + 0x32, &character.place_id.to_le_bytes());
        }
        let menu = sl2::fake::encrypt(&data, key);
        let slot = sl2::fake::encrypt(&[0; 4], key);
        let mut entries = vec![&slot[..]; 12];
        entries[10] = &menu;
        sl2::fake::container(&entries)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Character, save, save_with_key};
    use super::*;
    use crate::detect::sekiro;

    const ME: u64 = 76_561_198_000_000_000;
    const FRIEND: u64 = 76_561_198_000_000_777;

    fn two(seconds: [u32; 2]) -> Vec<u8> {
        save(
            ME,
            &[
                Character {
                    slot: 0,
                    seconds_played: seconds[0],
                    place_id: 5100,
                },
                Character {
                    slot: 9,
                    seconds_played: seconds[1],
                    place_id: 4005,
                },
            ],
        )
    }

    fn one(place_id: u32, key: &[u8; 16]) -> Vec<u8> {
        let character = Character {
            slot: 2,
            seconds_played: 60,
            place_id,
        };
        save_with_key(ME, &[character], key)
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
        let before = two([149_461, 3_600]);
        // No previous snapshot: the most played character.
        assert_eq!(
            detect_location(&before, None).as_deref(),
            Some("The Ringed City")
        );
        // The last slot was played since.
        let after = two([149_461, 3_700]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Firelink Shrine")
        );
        // Another account's save, or one that doesn't decrypt, says nothing
        // about which was played.
        for previous in [save(FRIEND, &[]), damaged(before)] {
            assert_eq!(
                detect_location(&after, Some(&previous)).as_deref(),
                Some("The Ringed City")
            );
        }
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
        assert_eq!(detect_location(&save(ME, &[]), None), None);
        // Another key, a damaged menu block, a file cut short in it.
        assert_eq!(detect_location(&one(4005, b"0123456789abcdef"), None), None);
        assert_eq!(detect_location(&damaged(saved.clone()), None), None);
        assert_eq!(detect_location(&saved[..menu_end(&saved) - 1], None), None);
        // Not a Dark Souls III save at all.
        assert_eq!(detect_location(b"", None), None);
        assert_eq!(detect_location(&sekiro::fake::save(ME, &[]), None), None);
    }
}
