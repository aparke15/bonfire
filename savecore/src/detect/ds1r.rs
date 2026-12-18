//! The Dark Souls Remastered PC save (`DRAKS0005.sl2`), as far as detecting
//! a location needs it.
//!
//! The file is an encrypted `.sl2` container (see [`sl2`]) of 11 entries:
//! the 10 character slots, then `USER_DATA010`, the menu block. Its data,
//! counted from its length field, has one in-use flag per slot at `+0xB4`
//! and the slots' load-menu summaries (`0x190` bytes each) from `+0xC4`. A
//! summary has Elden Ring's fields 2 bytes later: the play time in seconds
//! at `+0x28`, the map at `+0x30` and the place-name ID at `+0x34` (see
//! [`places`]). A place can be on a map named for another area (Darkroot
//! Basin is on `m16_00`), so the name comes from the place ID alone. The
//! menu block holds no SteamID.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md`). Nothing is copied from
//! another save tool; the key is a published constant (see [`KEY`]).

mod places;

use super::{
    sl2,
    summary::{InUse, Layout, Menu},
};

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

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` is the same file from the game's previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Dark Souls Remastered save, a
/// menu block that doesn't decrypt, no clear character, or a place the
/// game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    let menu = read_menu(current)?;
    let previous = previous.and_then(read_menu);
    let index = menu.played(previous.as_ref())?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Dark Souls Remastered save whose
/// menu block decrypts.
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

    /// A save with `characters`, holding just what [`read_menu`] reads,
    /// encrypted with the key as SL2Bonfire publishes it (written out apart
    /// from [`KEY`], so the tests check it). The offsets are written out rather
    /// than taken from [`LAYOUT`], so the tests check the layout too: they're
    /// the ones read from real saves (see the module docs).
    pub fn save(characters: &[Character]) -> Vec<u8> {
        let key = hex::decode("0123456789ABCDEFFEDCBA9876543210").unwrap();
        save_with_key(characters, &key.try_into().unwrap())
    }

    pub fn save_with_key(characters: &[Character], key: &[u8; 16]) -> Vec<u8> {
        let mut data = vec![0u8; 4 + 0x6_0000];
        let mut put = |at: usize, value: &[u8]| data[at..at + value.len()].copy_from_slice(value);
        put(0, &0x6_0000u32.to_le_bytes());
        for character in characters {
            let summary = 0xC4 + character.slot * 0x190;
            put(0xB4 + character.slot, &[1]);
            put(summary + 0x28, &character.seconds_played.to_le_bytes());
            put(summary + 0x34, &character.place_id.to_le_bytes());
        }
        sl2::fake::save(11, 10, &data, key)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Character, save, save_with_key};
    use super::*;
    use crate::detect::ds3;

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
}
