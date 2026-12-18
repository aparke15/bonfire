//! The Sekiro PC save (`S0000.sl2`), as far as detecting a location needs
//! it.
//!
//! The file is a BND4 container with fixed-size entries, laid out like
//! Elden Ring's (see [`crate::characters::elden_ring`]):
//!
//! - 10 character slots from `0x300`, each a 16-byte MD5 of its data
//!   followed by `0x100000` bytes of data.
//! - `USER_DATA010` at `0xA003A0`: an MD5, then `0x60000` bytes of data with
//!   the account's SteamID64 at `+0x24`, one in-use flag per slot at `+0xD4`
//!   and the slots' load-menu summaries (`0x218` bytes each) from `+0xE2`.
//!   As in Elden Ring, a summary has the play time in seconds at `+0x26`,
//!   the map at `+0x2E` and the place-name ID at `+0x32` (see [`places`]).
//!   Characters have no names.
//! - Another entry after that, left alone.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md`). Nothing is copied from
//! another save tool.

mod places;

use super::summary::{Layout, Menu};
use md5::{Digest, Md5};

/// The main save file. The game's backup (`S0000.sl2.bak`) is another copy.
pub const MAIN_FILES: [&str; 1] = ["S0000.sl2"];
const MENU_START: usize = 0xA0_03A0;
const MD5_LEN: usize = 0x10;
const MENU_LEN: usize = 0x6_0000;
const LAYOUT: Layout = Layout {
    steam_id: 0x24,
    in_use: 0xD4,
    first: 0xE2,
    len: 0x218,
    seconds_played: 0x26,
    place_id: 0x32,
};

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` is the same file from the game's previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Sekiro save, a damaged menu
/// block, no clear character, or a place the game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    let menu = read_menu(current)?;
    let previous = previous.and_then(read_menu);
    let index = menu.played(previous.as_ref())?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Sekiro save whose menu block
/// matches its MD5.
fn read_menu(bytes: &[u8]) -> Option<Menu> {
    if !bytes.starts_with(b"BND4") {
        return None;
    }
    let (md5, data) = bytes
        .get(MENU_START..MENU_START + MD5_LEN + MENU_LEN)?
        .split_at(MD5_LEN);
    if Md5::digest(data).as_slice() != md5 {
        return None;
    }
    LAYOUT.read(data)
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
    /// [`read_menu`] reads. The file offsets are written out rather than
    /// taken from [`LAYOUT`], so the tests check the layout too: they're the
    /// ones read from real saves (see the module docs).
    pub fn save(steam_id64: u64, characters: &[Character]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0xB6_03D0];
        bytes[..4].copy_from_slice(b"BND4");
        let data = 0xA0_03A0 + 0x10;
        let mut put = |at: usize, value: &[u8]| {
            bytes[data + at..data + at + value.len()].copy_from_slice(value)
        };
        put(0x24, &steam_id64.to_le_bytes());
        for character in characters {
            let summary = 0xE2 + character.slot * 0x218;
            put(0xD4 + character.slot, &[1]);
            put(summary + 0x26, &character.seconds_played.to_le_bytes());
            put(summary + 0x32, &character.place_id.to_le_bytes());
        }
        let digest = Md5::digest(&bytes[data..data + 0x6_0000]);
        bytes[data - 0x10..data].copy_from_slice(&digest);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Character, save};
    use super::*;

    const ME: u64 = 76_561_198_000_000_000;
    const FRIEND: u64 = 76_561_198_000_000_777;

    fn two(seconds: [u32; 2]) -> Vec<u8> {
        save(
            ME,
            &[
                Character {
                    slot: 0,
                    seconds_played: seconds[0],
                    place_id: 1100,
                },
                Character {
                    slot: 3,
                    seconds_played: seconds[1],
                    place_id: 2000,
                },
            ],
        )
    }

    #[test]
    fn the_played_character_s_place_is_named_with_the_game_s_text() {
        let before = two([310_765, 232_020]);
        // No previous snapshot: the most played character.
        assert_eq!(
            detect_location(&before, None).as_deref(),
            Some("Ashina Outskirts")
        );
        // Slot 3 was played since. The game's text has a double space in
        // this name; the table doesn't.
        let after = two([310_765, 232_120]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Senpou Temple, Mt. Kongo")
        );
        // Both changed: no clear character.
        assert_eq!(
            detect_location(&two([310_766, 232_120]), Some(&before)),
            None
        );
        // Another account's previous save says nothing about this one's.
        let theirs = save(
            FRIEND,
            &[Character {
                slot: 0,
                seconds_played: 1,
                place_id: 1100,
            }],
        );
        assert_eq!(
            detect_location(&after, Some(&theirs)).as_deref(),
            Some("Ashina Outskirts")
        );
        // A previous save that can't be read is no previous save.
        assert_eq!(
            detect_location(&after, Some(b"BND4")).as_deref(),
            Some("Ashina Outskirts")
        );
    }

    #[test]
    fn doubt_gives_no_location() {
        let unknown = save(
            ME,
            &[Character {
                slot: 0,
                seconds_played: 60,
                place_id: 99_999,
            }],
        );
        assert_eq!(detect_location(&unknown, None), None);
        assert_eq!(detect_location(&save(ME, &[]), None), None);

        // A menu block that doesn't match its MD5.
        let mut damaged = two([1, 2]);
        damaged[MENU_START + MD5_LEN + 1] ^= 1;
        assert_eq!(detect_location(&damaged, None), None);

        // Not a Sekiro save: too short, no BND4 header, or an Elden Ring
        // save, whose bytes there are a slot's data.
        let whole = two([1, 2]);
        assert_eq!(detect_location(&whole[..whole.len() / 2], None), None);
        let mut headless = whole.clone();
        headless[0] = b'X';
        assert_eq!(detect_location(&headless, None), None);
        let elden_ring = crate::characters::elden_ring::fake::save(
            ME,
            &[crate::characters::elden_ring::fake::Character {
                slot: 4,
                name: "Tarnished",
                level: 9,
                fill: 7,
            }],
        );
        assert_eq!(detect_location(&elden_ring, None), None);
    }
}
