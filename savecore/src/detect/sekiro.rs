//! The Sekiro PC save (`S0000.sl2`), as far as detecting a location and
//! moving characters need it.
//!
//! The file is a BND4 container with fixed-size entries, laid out like
//! Elden Ring's (see [`crate::characters::layout`]):
//!
//! - 10 character slots from `0x300`, each a 16-byte MD5 of its data
//!   followed by `0x100000` bytes of data. A slot's data records the
//!   owner's SteamID64 (at `+0x33E54` in every real save seen, and once more
//!   further on in one).
//! - `USER_DATA010` at `0xA003A0`: an MD5, then `0x60000` bytes of data with
//!   the account's SteamID64 at `+0x24`, one in-use flag per slot at `+0xD4`
//!   and the slots' load-menu summaries (`0x218` bytes each) from `+0xE2`.
//!   As in Elden Ring, a summary has the play time in seconds at `+0x26`,
//!   the map at `+0x2E` and the place-name ID at `+0x32` (see [`places`]).
//!   Characters have no names, and the load menu shows no level.
//! - Another entry after that, left alone.
//!
//! The offsets were read from real saves
//! (`docs/research/other-games-save-location.md` and
//! `other-games-character-transfer.md`). Nothing is copied from another save
//! tool.

mod places;

use super::summary::{InUse, Layout, Menu};
use crate::characters::layout::{Container, Plain, SaveLayout, u32_at};
use crate::snapshot::PlayTimes;

/// The main save file. The game's backup (`S0000.sl2.bak`) is another copy.
pub const MAIN_FILES: [&str; 1] = ["S0000.sl2"];
const LAYOUT: Layout = Layout {
    in_use: InUse::Flags(0xD4),
    first: 0xE2,
    len: 0x218,
    seconds_played: 0x26,
    place_id: 0x32,
};

/// The whole save, for moving characters. Only the main file holds them;
/// the backup ends in `.sl2.bak`.
pub(crate) const SAVE: SaveLayout = SaveLayout {
    what: "a Sekiro save",
    extensions: &[".sl2"],
    container: Container::Plain(Plain {
        slot_len: 0x10_0000,
        menu_len: 0x6_0000,
    }),
    steam_id: Some(0x24),
    summaries: LAYOUT,
    name: None,
    level: None,
    place: |summary| places::name(u32_at(summary, LAYOUT.place_id)),
};

/// Where the character being played is (see [`Menu::played`]) in the main
/// save file `current`, named with the game's own text ([`places`]).
/// `previous` holds the [`play_times`] of the same file in the game's
/// previous snapshot, if any.
/// `None` on any doubt: a file that isn't a Sekiro save, a damaged menu
/// block, no clear character, or a place the game's text doesn't name.
pub fn detect_location(current: &[u8], previous: Option<&PlayTimes>) -> Option<String> {
    let menu = read_menu(current)?;
    let index = menu.played(previous)?;
    places::name(menu.slots[index].place_id).map(str::to_string)
}

/// The summaries in `bytes`, when it's a Sekiro save whose menu block
/// matches its MD5.
fn read_menu(bytes: &[u8]) -> Option<Menu> {
    LAYOUT.read(&SAVE.menu(bytes)?)
}

/// The play times the game's next snapshot compares with this file's (see
/// [`PlayTimes`]), when `bytes` is a Sekiro save whose menu block
/// matches its MD5.
pub fn play_times(bytes: &[u8]) -> Option<PlayTimes> {
    read_menu(bytes).map(|menu| menu.recorded())
}

#[cfg(test)]
pub(crate) mod fake {
    use md5::{Digest, Md5};

    /// A character in a fake save: its slot, play time and place.
    pub struct Character {
        pub slot: usize,
        pub seconds_played: u32,
        pub place_id: u32,
    }

    /// The account [`save`]'s saves belong to.
    pub const ME: u64 = 76_561_198_000_000_000;
    /// Where a fake slot's data records the owner's SteamID64, as real
    /// saves' do.
    pub const ID_IN_SLOT: usize = 0x3_3E54;
    /// Where slot `slot`'s data starts in the file.
    pub fn slot_start(slot: usize) -> usize {
        0x310 + slot * 0x10_0010
    }
    /// Where the menu block's data starts in the file.
    pub const MENU: usize = 0xA0_03A0 + 0x10;

    /// [`account_save`] of [`ME`].
    pub fn save(characters: &[Character]) -> Vec<u8> {
        account_save(ME, characters)
    }

    /// A save of account `steam_id64` with `characters`, every MD5 valid.
    /// Each character's slot data starts with its play time, so copies can be
    /// told apart, and holds the ID at [`ID_IN_SLOT`]. The file offsets are
    /// written out rather than taken from [`super::SAVE`], so the tests check
    /// the layout too: they're the ones read from real saves (see the module
    /// docs).
    pub fn account_save(steam_id64: u64, characters: &[Character]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0xB6_03D0];
        bytes[..4].copy_from_slice(b"BND4");
        let id = steam_id64.to_le_bytes();
        let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
        put(MENU + 0x24, &id);
        for character in characters {
            let data = slot_start(character.slot);
            put(data, &character.seconds_played.to_le_bytes());
            put(data + ID_IN_SLOT, &id);
            let summary = MENU + 0xE2 + character.slot * 0x218;
            put(MENU + 0xD4 + character.slot, &[1]);
            put(summary + 0x26, &character.seconds_played.to_le_bytes());
            put(summary + 0x32, &character.place_id.to_le_bytes());
            // The summary's last byte, to check the whole summary moves.
            put(summary + 0x217, &[character.slot as u8 + 1]);
        }
        for slot in 0..10 {
            let data = slot_start(slot);
            let digest = Md5::digest(&bytes[data..data + 0x10_0000]);
            bytes[data - 0x10..data].copy_from_slice(&digest);
        }
        let digest = Md5::digest(&bytes[MENU..MENU + 0x6_0000]);
        bytes[MENU - 0x10..MENU].copy_from_slice(&digest);
        bytes
    }

    /// Slot `slot`'s data in `bytes`.
    pub fn slot_data(bytes: &[u8], slot: usize) -> &[u8] {
        &bytes[slot_start(slot)..slot_start(slot) + 0x10_0000]
    }

    /// Writes `value` at `at` in slot `slot`'s data, keeping its MD5 valid.
    pub fn put_in_slot(bytes: &mut [u8], slot: usize, at: usize, value: &[u8]) {
        let data = slot_start(slot);
        bytes[data + at..data + at + value.len()].copy_from_slice(value);
        let digest = Md5::digest(&bytes[data..data + 0x10_0000]);
        bytes[data - 0x10..data].copy_from_slice(&digest);
    }

    /// Slot `slot`'s summary in `bytes`.
    pub fn summary(bytes: &[u8], slot: usize) -> &[u8] {
        &bytes[MENU + 0xE2 + slot * 0x218..][..0x218]
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{self, Character, ME, save};
    use super::*;

    /// [`super::detect_location`], given the previous file itself.
    fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
        super::detect_location(current, previous.and_then(play_times).as_ref())
    }

    fn two(seconds: [u32; 2]) -> Vec<u8> {
        save(&[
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
        ])
    }

    #[test]
    fn the_played_character_s_place_is_named_with_the_game_s_text() {
        // Play times past 16 bits, so reading them 2 bytes early would
        // order them differently.
        let before = two([310_765, 60_000]);
        // No previous snapshot: the most played character.
        assert_eq!(
            detect_location(&before, None).as_deref(),
            Some("Ashina Outskirts")
        );
        // Slot 3 was played since. The game's text has a double space in
        // this name; the table doesn't.
        let after = two([310_765, 60_100]);
        assert_eq!(
            detect_location(&after, Some(&before)).as_deref(),
            Some("Senpou Temple, Mt. Kongo")
        );
        // Both changed: no clear character.
        assert_eq!(
            detect_location(&two([310_766, 60_100]), Some(&before)),
            None
        );
        // A previous save that can't be read is no previous save.
        assert_eq!(
            detect_location(&after, Some(b"BND4")).as_deref(),
            Some("Ashina Outskirts")
        );
    }

    #[test]
    fn doubt_gives_no_location() {
        let unknown = save(&[Character {
            slot: 0,
            seconds_played: 60,
            place_id: 99_999,
        }]);
        assert_eq!(detect_location(&unknown, None), None);
        assert_eq!(detect_location(&save(&[]), None), None);

        // A menu block that doesn't match its MD5.
        let mut damaged = two([1, 2]);
        damaged[fake::MENU + 1] ^= 1;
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

    const FRIEND: u64 = 76_561_198_000_000_777;

    fn character(slot: usize, seconds_played: u32, place_id: u32) -> Character {
        Character {
            slot,
            seconds_played,
            place_id,
        }
    }

    #[test]
    fn reads_the_slots_for_moving_characters() {
        let bytes = save(&[character(0, 3_725, 1100), character(3, 60_000, 2000)]);
        let info = SAVE.read(&bytes).unwrap();
        assert_eq!(info.steam_id64, Some(ME));
        let slots: Vec<_> = info
            .slots
            .iter()
            .map(|slot| {
                (
                    slot.active,
                    slot.seconds_played,
                    slot.place,
                    slot.checksum_ok,
                )
            })
            .collect();
        assert_eq!(slots[0], (true, 3_725, Some("Ashina Outskirts"), true));
        assert_eq!(
            slots[3],
            (true, 60_000, Some("Senpou Temple, Mt. Kongo"), true)
        );
        assert_eq!(slots[1], (false, 0, None, true));
        // Sekiro's load menu shows no names or levels.
        assert!(
            info.slots
                .iter()
                .all(|slot| slot.name.is_none() && slot.level.is_none())
        );
    }

    #[test]
    fn copies_a_character_into_another_slot() {
        let source = save(&[character(3, 60_000, 2000)]);
        let original = save(&[character(0, 3_725, 1100)]);
        let mut target = original.clone();
        // The entry after the menu block, which no MD5 here covers.
        let after_menu = fake::MENU + 0x6_0000;
        target[after_menu..].fill(0xAB);
        let report = SAVE.copy_character(&source, 3, &mut target, 5).unwrap();
        assert_eq!(report.name, None);
        assert_eq!(report.replaced, None);
        assert_eq!(report.steam_id_changed, None);

        let info = SAVE.read(&target).unwrap();
        assert!(info.slots.iter().all(|slot| slot.checksum_ok));
        assert!(info.slots[5].active);
        assert_eq!(info.slots[5].place, Some("Senpou Temple, Mt. Kongo"));
        assert_eq!(fake::slot_data(&target, 5), fake::slot_data(&source, 3));
        assert_eq!(fake::summary(&target, 5), fake::summary(&source, 3));
        // The rest is untouched.
        assert_eq!(fake::slot_data(&target, 0), fake::slot_data(&original, 0));
        assert_eq!(fake::summary(&target, 0), fake::summary(&original, 0));
        assert!(target[after_menu..].iter().all(|&byte| byte == 0xAB));
    }

    #[test]
    fn replacing_names_the_slot_replaced() {
        let source = save(&[character(0, 3_725, 1100), character(1, 100, 2000)]);
        let mut target = source.clone();
        let report = SAVE.copy_character(&source, 0, &mut target, 1).unwrap();
        assert_eq!(report.replaced.as_deref(), Some("the character in slot 2"));
        let info = SAVE.read(&target).unwrap();
        assert_eq!(info.slots[1].seconds_played, 3_725);
        assert_eq!(info.slots[1].place, Some("Ashina Outskirts"));
    }

    #[test]
    fn moving_to_another_account_rewrites_every_copy_of_the_id() {
        // A second copy further on, as one real slot has.
        let mut source = fake::account_save(FRIEND, &[character(2, 500, 1100)]);
        fake::put_in_slot(&mut source, 2, 0xF_3E84, &FRIEND.to_le_bytes());
        let mut target = save(&[]);
        let report = SAVE.copy_character(&source, 2, &mut target, 0).unwrap();
        assert_eq!(report.steam_id_changed, Some((FRIEND, ME)));
        assert_eq!(report.steam_id_occurrences, 2);
        let data = fake::slot_data(&target, 0);
        let id_at = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        assert_eq!((id_at(fake::ID_IN_SLOT), id_at(0xF_3E84)), (ME, ME));
        let info = SAVE.read(&target).unwrap();
        assert_eq!(info.steam_id64, Some(ME));
        assert!(info.slots[0].checksum_ok);

        // Without the ID in its data, a character can't be moved safely.
        fake::put_in_slot(&mut source, 2, fake::ID_IN_SLOT, &[0; 8]);
        fake::put_in_slot(&mut source, 2, 0xF_3E84, &[0; 8]);
        let empty = save(&[]);
        let mut target = empty.clone();
        let error = SAVE.copy_character(&source, 2, &mut target, 0).unwrap_err();
        assert!(error.to_string().contains("account's ID"), "{error}");
        assert_eq!(target, empty);
    }

    #[test]
    fn refuses_empty_or_damaged_slots_and_menu_blocks() {
        let good = save(&[character(0, 3_725, 1100)]);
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
        let mut damaged_slot = good.clone();
        damaged_slot[fake::slot_start(0) + 5] ^= 1;
        assert!(copy(&damaged_slot, 0, &good, 1).contains("slot 1 of the source save fails"));
        // A summary from a damaged menu block can't be trusted, and copying
        // into one would give it a new, matching MD5.
        let mut damaged_menu = good.clone();
        damaged_menu[fake::MENU + 1] ^= 1;
        assert!(copy(&damaged_menu, 0, &good, 1).contains("source save's menu block"));
        assert!(copy(&good, 0, &damaged_menu, 1).contains("your save's menu block"));
        let error = SAVE.read(&damaged_menu).unwrap_err().to_string();
        assert!(error.contains("menu block fails its checksum"), "{error}");

        // Not a Sekiro save: too short, or an Elden Ring save, whose bytes
        // there are a slot's data.
        assert!(SAVE.read(&good[..good.len() / 2]).is_err());
        let elden_ring = crate::characters::elden_ring::fake::save(ME, &[]);
        assert!(SAVE.read(&elden_ring).is_err());
    }
}
