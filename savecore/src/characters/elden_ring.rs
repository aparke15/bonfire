//! The Elden Ring PC save format (`ER0000.sl2`; Seamless Co-op's
//! `ER0000.co2` is the same), as far as moving characters needs it.
//!
//! The file is a BND4 container with fixed-size entries:
//!
//! - 10 character slots from `0x300`, each a 16-byte MD5 of its data
//!   followed by `0x280000` bytes of data.
//! - `USER_DATA010` at `0x19003A0`: an MD5, then `0x60000` bytes of data
//!   with the account's SteamID64 at `+0x4`, one in-use flag per slot at
//!   `+0x1954`, and the slots' profile summaries (`0x24C` bytes each, what
//!   the load menu shows: name, level, appearance, equipment) at `+0x195E`.
//!   A summary starts with the name, 16 UTF-16 code units, with the level
//!   at `+0x22`, the play time in seconds at `+0x26`, the map the character
//!   is in at `+0x2E` and the place-name ID of where it is at `+0x32` (see
//!   [`places`]).
//! - More entries after that (the game's regulation), left alone.
//!
//! The game rejects a file whose MD5s don't match. A slot's data also
//! records the owner's SteamID64; a character moved to another account's
//! save gets the new ID, or the game won't load it.
//!
//! Offsets match the community's documentation of the format and
//! established save tools.

mod places;

use anyhow::{bail, ensure};
use md5::{Digest, Md5};
use std::fmt;

pub const SLOT_COUNT: usize = 10;
/// The main save files, vanilla's before Seamless Co-op's. Other files with
/// the same name in subfolders (`practicing/ER0000.sl2`) are other saves.
pub const MAIN_FILES: [&str; 2] = ["ER0000.sl2", "ER0000.co2"];
const SLOTS_START: usize = 0x300;
const MD5_LEN: usize = 0x10;
const SLOT_DATA_LEN: usize = 0x28_0000;
const SLOT_STRIDE: usize = MD5_LEN + SLOT_DATA_LEN;
const GENERAL_START: usize = SLOTS_START + SLOT_COUNT * SLOT_STRIDE;
const GENERAL_DATA_LEN: usize = 0x6_0000;
const STEAM_ID_OFFSET: usize = 0x4;
const ACTIVE_OFFSET: usize = 0x1954;
const PROFILES_OFFSET: usize = 0x195E;
const PROFILE_LEN: usize = 0x24C;
const NAME_UNITS: usize = 16;
const LEVEL_OFFSET: usize = 0x22;
const SECONDS_PLAYED_OFFSET: usize = 0x26;
const MAP_ID_OFFSET: usize = 0x2E;
const PLACE_ID_OFFSET: usize = 0x32;
/// The smallest file that holds every part above.
pub const MIN_LEN: usize = GENERAL_START + MD5_LEN + GENERAL_DATA_LEN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// 0-based.
    pub index: usize,
    /// The load menu lists the slot.
    pub active: bool,
    pub name: Option<String>,
    pub level: u32,
    /// The character's play time. The game counts it only while the
    /// character is loaded, so it tells which character was played.
    pub seconds_played: u32,
    /// The map the character is in.
    pub map_id: MapId,
    /// The place-name ID of where the character is (see [`place_name`]).
    pub place_id: u32,
    /// The slot's data matches its MD5.
    pub checksum_ok: bool,
}

/// A map ID as the save stores it: four bytes, little-endian, written
/// `mAA_BB_CC_DD` (`[0, 36, 42, 60]` is `m60_42_36_00`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MapId(pub [u8; 4]);

impl MapId {
    /// `AA`: 60 is the base game's open world, 61 the DLC's; legacy
    /// dungeons, caves and DLC areas have their own.
    pub fn area(self) -> u8 {
        self.0[3]
    }

    /// `BB`: which part of the area.
    pub fn block(self) -> u8 {
        self.0[2]
    }
}

impl fmt::Display for MapId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [d, c, b, a] = self.0;
        write!(f, "m{a:02}_{b:02}_{c:02}_{d:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveInfo {
    pub steam_id64: u64,
    pub slots: Vec<Slot>,
    pub general_checksum_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyReport {
    /// The character that was in the destination slot, if the slot was in use.
    pub replaced: Option<String>,
    pub name: Option<String>,
    /// SteamID64 rewritten from → to, when the files belong to different
    /// accounts.
    pub steam_id_changed: Option<(u64, u64)>,
    /// How many times the source account's ID was found and replaced in the
    /// slot's data.
    pub steam_id_occurrences: usize,
}

fn check(bytes: &[u8]) -> anyhow::Result<()> {
    ensure!(
        bytes.starts_with(b"BND4"),
        "not an Elden Ring save (no BND4 header)"
    );
    ensure!(
        bytes.len() >= MIN_LEN,
        "not an Elden Ring save ({} bytes, expected at least {MIN_LEN})",
        bytes.len()
    );
    Ok(())
}

fn slot_data(index: usize) -> std::ops::Range<usize> {
    let start = SLOTS_START + index * SLOT_STRIDE + MD5_LEN;
    start..start + SLOT_DATA_LEN
}

fn slot_md5(index: usize) -> std::ops::Range<usize> {
    let start = SLOTS_START + index * SLOT_STRIDE;
    start..start + MD5_LEN
}

fn general_data() -> std::ops::Range<usize> {
    let start = GENERAL_START + MD5_LEN;
    start..start + GENERAL_DATA_LEN
}

fn general_md5() -> std::ops::Range<usize> {
    GENERAL_START..GENERAL_START + MD5_LEN
}

fn profile(index: usize) -> std::ops::Range<usize> {
    let start = GENERAL_START + MD5_LEN + PROFILES_OFFSET + index * PROFILE_LEN;
    start..start + PROFILE_LEN
}

fn active_flag(index: usize) -> usize {
    GENERAL_START + MD5_LEN + ACTIVE_OFFSET + index
}

fn steam_id_range() -> std::ops::Range<usize> {
    let start = GENERAL_START + MD5_LEN + STEAM_ID_OFFSET;
    start..start + 8
}

fn md5(bytes: &[u8]) -> [u8; MD5_LEN] {
    Md5::digest(bytes).into()
}

fn check_index(index: usize) -> anyhow::Result<()> {
    if index >= SLOT_COUNT {
        bail!(
            "slot {} doesn't exist (slots are 1 to {SLOT_COUNT})",
            index + 1
        );
    }
    Ok(())
}

pub fn steam_id64(bytes: &[u8]) -> anyhow::Result<u64> {
    check(bytes)?;
    Ok(u64::from_le_bytes(
        bytes[steam_id_range()].try_into().expect("8 bytes"),
    ))
}

/// Reads the account and the 10 slots.
pub fn read(bytes: &[u8]) -> anyhow::Result<SaveInfo> {
    let mut info = read_unhashed(bytes)?;
    for slot in &mut info.slots {
        slot.checksum_ok = slot_checksum_ok(bytes, slot.index);
    }
    Ok(info)
}

/// [`read`] without hashing the slots' data (2.5 MB each), so every
/// `checksum_ok` is false: see [`slot_checksum_ok`].
fn read_unhashed(bytes: &[u8]) -> anyhow::Result<SaveInfo> {
    check(bytes)?;
    let slots = (0..SLOT_COUNT)
        .map(|index| {
            let summary = &bytes[profile(index)];
            let units = summary[..NAME_UNITS * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .take_while(|unit| *unit != 0)
                .collect::<Vec<_>>();
            let name = String::from_utf16(&units)
                .ok()
                .filter(|name| !name.trim().is_empty());
            let u32_at = |offset: usize| {
                u32::from_le_bytes(summary[offset..offset + 4].try_into().expect("4 bytes"))
            };
            Slot {
                index,
                active: bytes[active_flag(index)] != 0,
                name,
                level: u32_at(LEVEL_OFFSET),
                seconds_played: u32_at(SECONDS_PLAYED_OFFSET),
                map_id: MapId(u32_at(MAP_ID_OFFSET).to_le_bytes()),
                place_id: u32_at(PLACE_ID_OFFSET),
                checksum_ok: false,
            }
        })
        .collect();
    Ok(SaveInfo {
        steam_id64: steam_id64(bytes)?,
        slots,
        general_checksum_ok: md5(&bytes[general_data()]) == bytes[general_md5()],
    })
}

/// Whether slot `index`'s data in `bytes` matches its MD5.
fn slot_checksum_ok(bytes: &[u8], index: usize) -> bool {
    md5(&bytes[slot_data(index)]) == bytes[slot_md5(index)]
}

/// The slot of the character being played: of the in-use slots, the one
/// whose play time changed since `previous` (this account's save in the
/// game's previous snapshot). With no previous save, or no change, the one
/// with the most play time (the first of equals). `None` when no slot is in
/// use, or when several changed, since then which was played last is unknown.
pub fn played_slot(current: &SaveInfo, previous: Option<&SaveInfo>) -> Option<usize> {
    let in_use = || current.slots.iter().filter(|slot| slot.active);
    // Another account's save says nothing about this one's characters.
    let previous = previous.filter(|previous| previous.steam_id64 == current.steam_id64);
    if let Some(previous) = previous {
        let mut changed = in_use()
            .filter(|slot| slot.seconds_played != previous.slots[slot.index].seconds_played);
        match (changed.next(), changed.next()) {
            (Some(slot), None) => return Some(slot.index),
            (Some(_), Some(_)) => return None,
            (None, _) => {}
        }
    }
    in_use()
        .rev()
        .max_by_key(|slot| slot.seconds_played)
        .map(|slot| slot.index)
}

/// The name of the place the character in `slot` is, from our own table
/// (see [`places`]). `None` for an empty slot, and for a place ID the table
/// doesn't know or that doesn't fit the slot's map (a modded game, or a game
/// update).
pub fn place_name(slot: &Slot) -> Option<&'static str> {
    slot.active
        .then(|| places::name(slot.place_id, slot.map_id))
        .flatten()
}

/// Where the character being played is (see [`played_slot`]), in the main
/// save file `current`: its region ([`place_name`]) and the Site of Grace it
/// last rested at ([`grace::location`]), as "Region — Grace". `previous` is
/// the same file from the game's previous snapshot, if any.
///
/// Each half is dropped on its own doubt: an unknown grace (none found,
/// several, or one our table doesn't name), or a slot whose data fails its
/// checksum, leaves the region; an unknown place leaves the grace, whose name
/// comes from the game's own data. `None` when neither is known, and on any
/// doubt about the character: a file that isn't a readable save, a damaged
/// summary block, or no clear character.
pub fn detect_location(current: &[u8], previous: Option<&[u8]>) -> Option<String> {
    // Only the played slot's data is used, so only its checksum is checked.
    let info = read_unhashed(current)
        .ok()
        .filter(|info| info.general_checksum_ok)?;
    let previous = previous
        .and_then(|previous| read_unhashed(previous).ok())
        .filter(|info| info.general_checksum_ok);
    let index = played_slot(&info, previous.as_ref())?;
    slot_location(current, &info, index)
}

/// Where the character in slot `index` of the save `bytes` (read as `info`)
/// is: see [`detect_location`].
fn slot_location(bytes: &[u8], info: &SaveInfo, index: usize) -> Option<String> {
    let slot = &info.slots[index];
    let region = place_name(slot);
    if slot_checksum_ok(bytes, index) {
        grace::location(bytes, index, region)
    } else {
        region.map(str::to_string)
    }
}

/// Copies the character in `source`'s slot `from` into `target`'s slot
/// `to`: the slot's data, its load-menu summary and its in-use flag. The
/// SteamID64 inside the copied data becomes `target`'s, and the checksums
/// are recomputed. `source` and `target` may be the same save (read before
/// writing).
pub fn copy_character(
    source: &[u8],
    from: usize,
    target: &mut [u8],
    to: usize,
) -> anyhow::Result<CopyReport> {
    check_index(from)?;
    check_index(to)?;
    let source_info = read(source)?;
    let target_info = read(target)?;
    let slot = &source_info.slots[from];
    if !slot.active {
        bail!("slot {} of the source save is empty", from + 1);
    }
    if !slot.checksum_ok {
        bail!(
            "slot {} of the source save fails its checksum (the save is damaged)",
            from + 1
        );
    }
    let replaced = target_info.slots[to]
        .active
        .then(|| target_info.slots[to].name.clone().unwrap_or_default());

    let mut data = source[slot_data(from)].to_vec();
    let summary = source[profile(from)].to_vec();
    let (old_id, new_id) = (source_info.steam_id64, target_info.steam_id64);
    let mut occurrences = 0;
    let steam_id_changed =
        (old_id != new_id && old_id != 0 && new_id != 0).then_some((old_id, new_id));
    if steam_id_changed.is_some() {
        let (old, new) = (old_id.to_le_bytes(), new_id.to_le_bytes());
        let mut at = 0;
        while let Some(found) = data[at..].windows(8).position(|window| window == old) {
            let start = at + found;
            data[start..start + 8].copy_from_slice(&new);
            occurrences += 1;
            at = start + 8;
        }
        if occurrences == 0 {
            bail!(
                "couldn't find the source account's ID in the character's data, so it can't be moved to another account safely"
            );
        }
    }

    target[slot_data(to)].copy_from_slice(&data);
    let digest = md5(&target[slot_data(to)]);
    target[slot_md5(to)].copy_from_slice(&digest);
    target[profile(to)].copy_from_slice(&summary);
    target[active_flag(to)] = 1;
    let digest = md5(&target[general_data()]);
    target[general_md5()].copy_from_slice(&digest);

    Ok(CopyReport {
        replaced,
        name: slot.name.clone(),
        steam_id_changed,
        steam_id_occurrences: occurrences,
    })
}

pub mod grace;

/// Builds saves for tests: the right size and layout, valid checksums.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    pub struct Character<'a> {
        pub slot: usize,
        pub name: &'a str,
        pub level: u32,
        /// Fills the slot's data, so copies can be told apart.
        pub fill: u8,
    }

    /// Where a fake slot's data records the owner's SteamID64.
    pub const ID_IN_SLOT: usize = 0x1_0000;

    pub fn save(steam_id64: u64, characters: &[Character<'_>]) -> Vec<u8> {
        let mut bytes = vec![0u8; MIN_LEN + 0x100];
        bytes[..4].copy_from_slice(b"BND4");
        bytes[steam_id_range()].copy_from_slice(&steam_id64.to_le_bytes());
        for character in characters {
            let data = slot_data(character.slot);
            bytes[data.clone()].fill(character.fill);
            let id_at = data.start + ID_IN_SLOT;
            bytes[id_at..id_at + 8].copy_from_slice(&steam_id64.to_le_bytes());
            let summary = profile(character.slot);
            for (i, unit) in character.name.encode_utf16().enumerate() {
                bytes[summary.start + i * 2..summary.start + i * 2 + 2]
                    .copy_from_slice(&unit.to_le_bytes());
            }
            let level = summary.start + LEVEL_OFFSET;
            bytes[level..level + 4].copy_from_slice(&character.level.to_le_bytes());
            // Something past the name and level, to check the whole summary moves.
            bytes[summary.end - 1] = character.fill;
            bytes[active_flag(character.slot)] = 1;
        }
        for index in 0..SLOT_COUNT {
            let digest = md5(&bytes[slot_data(index)]);
            bytes[slot_md5(index)].copy_from_slice(&digest);
        }
        let digest = md5(&bytes[general_data()]);
        bytes[general_md5()].copy_from_slice(&digest);
        bytes
    }

    /// Real saves from `savecore/testdata/elden-ring` (see its README), with
    /// the owner's SteamID replaced by this one.
    pub const FIXTURE_ID: u64 = 76_561_197_960_265_729;

    pub fn fixture(name: &str) -> Vec<u8> {
        use std::io::Read;
        let path = format!(
            "{}/testdata/elden-ring/{name}.zip",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut bytes = Vec::new();
        archive
            .by_name("ER0000.sl2")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    }

    /// `played-before.sl2` or `played-after.sl2` with real slot data, so
    /// their characters have graces. Those fixtures keep only the profile
    /// summaries; slots 0, 1 and 3–6 of `locations.sl2` come from the same
    /// quicksave as `played-before.sl2` (see the README), so their data is
    /// copied in, with the slot checksums recomputed. In `played-after.sl2`,
    /// slot 6's data is then 73 seconds of play older than its summary.
    pub fn played_with_graces(name: &str) -> Vec<u8> {
        let mut bytes = fixture(name);
        let locations = fixture("locations.sl2");
        let (played, source) = (read(&bytes).unwrap(), read(&locations).unwrap());
        for index in [0, 1, 3, 4, 5, 6] {
            assert_eq!(played.slots[index].name, source.slots[index].name);
            bytes[slot_data(index)].copy_from_slice(&locations[slot_data(index)]);
            let digest = md5(&bytes[slot_data(index)]);
            bytes[slot_md5(index)].copy_from_slice(&digest);
        }
        bytes
    }

    pub fn slot_fill(bytes: &[u8], slot: usize) -> u8 {
        bytes[slot_data(slot).start]
    }

    pub fn summary_tail(bytes: &[u8], slot: usize) -> u8 {
        bytes[profile(slot).end - 1]
    }

    pub fn id_in_slot(bytes: &[u8], slot: usize) -> u64 {
        let at = slot_data(slot).start + ID_IN_SLOT;
        u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::{fake::*, *};

    const ME: u64 = 76_561_198_000_000_000;
    const FRIEND: u64 = 76_561_198_000_000_777;

    #[test]
    fn layout_matches_the_known_offsets() {
        // Cross-checked against established tools' absolute offsets.
        assert_eq!(slot_md5(0).start, 0x300);
        assert_eq!(slot_data(0), 0x310..0x28_0310);
        assert_eq!(slot_data(9).start, 0x16_803A0);
        assert_eq!(GENERAL_START, 0x19_003A0);
        assert_eq!(steam_id_range().start, 26_215_348);
        assert_eq!(profile(0).start, 0x19_01D0E);
        assert_eq!(profile(1).start, 0x19_01F5A);
        assert_eq!(active_flag(0), 0x19_01D04);
        assert_eq!(profile(0).start + LEVEL_OFFSET, 0x19_01D0E + 34);
        assert_eq!(general_data().end - 1, 0x19_603AF);
    }

    #[test]
    fn reads_slots() {
        let save = save(
            ME,
            &[
                Character {
                    slot: 0,
                    name: "Tarnished",
                    level: 120,
                    fill: 1,
                },
                Character {
                    slot: 3,
                    name: "Melinaの騎士",
                    level: 9,
                    fill: 2,
                },
            ],
        );
        let info = read(&save).unwrap();
        assert_eq!(info.steam_id64, ME);
        assert!(info.general_checksum_ok);
        assert_eq!(info.slots.len(), 10);
        assert_eq!(info.slots[0].name.as_deref(), Some("Tarnished"));
        assert_eq!(info.slots[0].level, 120);
        assert!(info.slots[0].active && info.slots[0].checksum_ok);
        assert_eq!(info.slots[3].name.as_deref(), Some("Melinaの騎士"));
        assert!(!info.slots[1].active);
        assert_eq!(info.slots[1].name, None);
    }

    #[test]
    fn rejects_other_files() {
        assert!(read(b"not a save").is_err());
        let mut save = save(ME, &[]);
        save[0] = b'X';
        assert!(read(&save).is_err());
        assert!(read(&save[..MIN_LEN - 1]).is_err());
    }

    #[test]
    fn copies_within_one_account() {
        let source = save(
            ME,
            &[Character {
                slot: 2,
                name: "Runner",
                level: 1,
                fill: 7,
            }],
        );
        let mut target = save(
            ME,
            &[Character {
                slot: 0,
                name: "Main",
                level: 150,
                fill: 3,
            }],
        );
        let report = copy_character(&source, 2, &mut target, 5).unwrap();
        assert_eq!(report.name.as_deref(), Some("Runner"));
        assert_eq!(report.replaced, None);
        assert_eq!(report.steam_id_changed, None);

        let info = read(&target).unwrap();
        assert!(info.general_checksum_ok);
        assert!(info.slots.iter().all(|slot| slot.checksum_ok));
        assert_eq!(info.slots[5].name.as_deref(), Some("Runner"));
        assert!(info.slots[5].active);
        assert_eq!(slot_fill(&target, 5), 7);
        assert_eq!(summary_tail(&target, 5), 7);
        // The rest is untouched.
        assert_eq!(info.slots[0].name.as_deref(), Some("Main"));
        assert_eq!(slot_fill(&target, 0), 3);
        assert_eq!(&target[MIN_LEN..], &source[MIN_LEN..]);
    }

    #[test]
    fn moving_to_another_account_rewrites_the_steam_id() {
        let source = save(
            FRIEND,
            &[Character {
                slot: 0,
                name: "Guest",
                level: 50,
                fill: 9,
            }],
        );
        let mut target = save(
            ME,
            &[Character {
                slot: 0,
                name: "Main",
                level: 150,
                fill: 3,
            }],
        );
        let report = copy_character(&source, 0, &mut target, 0).unwrap();
        assert_eq!(report.replaced.as_deref(), Some("Main"));
        assert_eq!(report.steam_id_changed, Some((FRIEND, ME)));
        assert_eq!(report.steam_id_occurrences, 1);
        assert_eq!(id_in_slot(&target, 0), ME);
        let info = read(&target).unwrap();
        assert_eq!(info.steam_id64, ME);
        assert!(info.slots[0].checksum_ok && info.general_checksum_ok);
        assert_eq!(info.slots[0].name.as_deref(), Some("Guest"));
    }

    #[test]
    fn duplicates_a_character_within_the_same_save() {
        let original = save(
            ME,
            &[Character {
                slot: 0,
                name: "Main",
                level: 150,
                fill: 3,
            }],
        );
        let mut target = original.clone();
        copy_character(&original, 0, &mut target, 1).unwrap();
        let info = read(&target).unwrap();
        assert_eq!(info.slots[1].name.as_deref(), Some("Main"));
        assert!(info.slots[1].checksum_ok && info.general_checksum_ok);
    }

    #[test]
    fn refuses_empty_damaged_or_missing_slots() {
        let source = save(
            ME,
            &[Character {
                slot: 0,
                name: "Main",
                level: 1,
                fill: 3,
            }],
        );
        let mut target = save(ME, &[]);
        assert!(
            copy_character(&source, 1, &mut target, 0)
                .unwrap_err()
                .to_string()
                .contains("empty")
        );
        assert!(copy_character(&source, 0, &mut target, 10).is_err());
        let mut damaged = source.clone();
        damaged[slot_data(0).start + 5] ^= 0xFF;
        let error = copy_character(&damaged, 0, &mut target, 0).unwrap_err();
        assert!(error.to_string().contains("checksum"), "{error}");
        // Nothing was written.
        assert_eq!(target, save(ME, &[]));
    }

    #[test]
    fn reads_the_real_save_fixtures() {
        let info = read(&fixture("locations.sl2")).unwrap();
        assert_eq!(info.steam_id64, FIXTURE_ID);
        assert!(info.general_checksum_ok);
        let in_use: Vec<_> = info
            .slots
            .iter()
            .filter(|slot| slot.active)
            .map(|slot| (slot.name.as_deref().unwrap(), slot.level, slot.checksum_ok))
            .collect();
        assert_eq!(
            in_use,
            [
                ("Char A", 1, true),
                ("Char B", 94, true),
                ("Char C", 1, true),
                ("Char D", 1, true),
                ("Char E", 36, true),
                ("Char F", 1, true),
                ("Char G", 9, true),
                ("Char G", 9, true),
            ]
        );
        for name in ["played-before.sl2", "played-after.sl2"] {
            let info = read(&fixture(name)).unwrap();
            assert_eq!(info.steam_id64, FIXTURE_ID);
            assert_eq!(info.slots.iter().filter(|slot| slot.active).count(), 7);
        }
    }

    /// Rewrites a u32 of slot `index`'s profile summary, keeping the
    /// checksums valid, as a mod or a game update might.
    fn set_summary_u32(bytes: &mut [u8], index: usize, offset: usize, value: u32) {
        let at = profile(index).start + offset;
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let digest = md5(&bytes[general_data()]);
        bytes[general_md5()].copy_from_slice(&digest);
    }

    #[test]
    fn names_where_each_character_is() {
        let bytes = fixture("locations.sl2");
        let info = read(&bytes).unwrap();
        let places: Vec<_> = info
            .slots
            .iter()
            .map(|slot| {
                (
                    slot.map_id.to_string(),
                    slot.place_id,
                    place_name(slot),
                    slot_location(&bytes, &info, slot.index),
                )
            })
            .collect();
        let expected = [
            (
                "m11_10_00_00",
                11100,
                Some("Roundtable Hold"),
                Some("Roundtable Hold — Table of Lost Grace"),
            ),
            (
                "m21_01_00_00",
                21010,
                Some("Specimen Storehouse"),
                Some("Specimen Storehouse — Dark Chamber Entrance"),
            ),
            (
                "m60_43_53_00",
                63002,
                Some("Capital Outskirts"),
                Some("Capital Outskirts — Outer Wall Battleground"),
            ),
            (
                "m13_00_00_00",
                13000,
                Some("Crumbling Farum Azula"),
                Some("Crumbling Farum Azula — Dragon Temple"),
            ),
            (
                "m10_00_00_00",
                10000,
                Some("Stormveil Castle"),
                Some("Stormveil Castle — Secluded Cell"),
            ),
            (
                "m60_52_53_00",
                65001,
                Some("Flame Peak"),
                Some("Flame Peak — Foot of the Forge"),
            ),
            (
                "m60_43_37_00",
                61000,
                Some("Limgrave"),
                Some("Limgrave — Agheel Lake North"),
            ),
            (
                "m60_42_36_00",
                61000,
                Some("Limgrave"),
                Some("Limgrave — The First Step"),
            ),
            ("m00_00_00_00", 0, None, None),
            ("m00_00_00_00", 0, None, None),
        ]
        .map(|(map, id, region, location)| {
            (map.to_string(), id, region, location.map(str::to_string))
        });
        assert_eq!(places, expected);

        // The same through `detect_location`, with each slot in turn the
        // one whose play time changed.
        for (slot, (.., location)) in info.slots.iter().zip(&expected).take(8) {
            let mut previous = bytes.clone();
            let seconds = slot.seconds_played - 1;
            set_summary_u32(&mut previous, slot.index, SECONDS_PLAYED_OFFSET, seconds);
            assert_eq!(
                &detect_location(&bytes, Some(&previous)),
                location,
                "slot {}",
                slot.index
            );
        }
    }

    #[test]
    fn the_played_character_is_the_one_whose_play_time_changed() {
        let (before_bytes, after_bytes) =
            (fixture("played-before.sl2"), fixture("played-after.sl2"));
        let before = read(&before_bytes).unwrap();
        let after = read(&after_bytes).unwrap();
        assert_eq!(before.slots[6].seconds_played, 8 * 60 + 16);
        assert_eq!(after.slots[6].seconds_played, 9 * 60 + 29);
        assert_eq!(played_slot(&after, Some(&before)), Some(6));
        let (with_graces_before, with_graces_after) = (
            fake::played_with_graces("played-before.sl2"),
            fake::played_with_graces("played-after.sl2"),
        );
        assert_eq!(
            detect_location(&with_graces_after, Some(&with_graces_before)).as_deref(),
            Some("Limgrave — Agheel Lake North")
        );
        // These fixtures have no slot data, so no grace: the region alone.
        assert_eq!(
            detect_location(&after_bytes, Some(&before_bytes)).as_deref(),
            Some("Limgrave")
        );

        // With no previous save, or no change, the most played in-use slot:
        // slot 0, not slot 9, which has more play time but isn't in use.
        assert!(!after.slots[9].active);
        assert!(after.slots[9].seconds_played > after.slots[0].seconds_played);
        assert_eq!(played_slot(&after, None), Some(0));
        assert_eq!(played_slot(&after, Some(&after)), Some(0));
        assert_eq!(
            detect_location(&with_graces_after, None).as_deref(),
            Some("Roundtable Hold — Table of Lost Grace")
        );

        // Another account's previous save doesn't count.
        let mut other = before.clone();
        other.steam_id64 += 1;
        assert_eq!(played_slot(&after, Some(&other)), Some(0));

        // Two characters played since: which was last is unknown.
        let mut both = after.clone();
        both.slots[2].seconds_played += 1;
        assert_eq!(played_slot(&both, Some(&before)), None);

        assert_eq!(played_slot(&read(&save(ME, &[])).unwrap(), None), None);
    }

    #[test]
    fn an_unknown_place_or_a_modded_save_gives_no_region() {
        // Without slot data there's no grace, so no region means no location.
        let original = fixture("played-after.sl2");
        let before = fixture("played-before.sl2");
        let detect = |bytes: &[u8]| detect_location(bytes, Some(&before));
        assert_eq!(detect(&original).as_deref(), Some("Limgrave"));

        // A place ID the table doesn't know.
        let mut unknown = original.clone();
        set_summary_u32(&mut unknown, 6, PLACE_ID_OFFSET, 99999);
        assert_eq!(detect(&unknown), None);

        // A known place ID on a map it doesn't belong to, as a mod that
        // reuses IDs would give.
        let mut modded = original.clone();
        set_summary_u32(&mut modded, 6, PLACE_ID_OFFSET, 10000);
        assert_eq!(detect(&modded), None);
        let mut moved = original.clone();
        set_summary_u32(
            &mut moved,
            6,
            MAP_ID_OFFSET,
            u32::from_le_bytes([0, 0, 0, 10]),
        );
        assert_eq!(detect(&moved), None);

        // A summary block that fails its checksum.
        let mut damaged = original.clone();
        damaged[profile(6).start + PLACE_ID_OFFSET] ^= 0xFF;
        assert_eq!(detect(&damaged), None);

        // Not a save at all.
        assert_eq!(detect(b"not a save"), None);
        assert_eq!(detect(&original[..MIN_LEN - 1]), None);
    }

    /// The grace's name comes from the game's own data, so it stands on its
    /// own when the region is unknown, rather than giving no location.
    #[test]
    fn an_unknown_region_leaves_the_grace() {
        let original = fake::played_with_graces("played-after.sl2");
        let before = fake::played_with_graces("played-before.sl2");
        let detect = |bytes: &[u8]| detect_location(bytes, Some(&before));
        assert_eq!(
            detect(&original).as_deref(),
            Some("Limgrave — Agheel Lake North")
        );

        let mut unknown = original.clone();
        set_summary_u32(&mut unknown, 6, PLACE_ID_OFFSET, 99999);
        assert_eq!(detect(&unknown).as_deref(), Some("Agheel Lake North"));
        let mut moved = original.clone();
        set_summary_u32(
            &mut moved,
            6,
            MAP_ID_OFFSET,
            u32::from_le_bytes([0, 0, 0, 10]),
        );
        assert_eq!(detect(&moved).as_deref(), Some("Agheel Lake North"));

        // A damaged summary block still gives nothing: which character was
        // played is in doubt.
        let mut damaged = original.clone();
        damaged[profile(6).start + PLACE_ID_OFFSET] ^= 0xFF;
        assert_eq!(detect(&damaged), None);
    }

    #[test]
    fn a_damaged_slot_leaves_the_region() {
        let mut damaged = fake::played_with_graces("played-after.sl2");
        let before = fake::played_with_graces("played-before.sl2");
        // Past the grace, in the zeroed tail, so the scan alone would still
        // find it.
        let last = slot_data(6).end - 1;
        damaged[last] ^= 0xFF;
        assert!(!read(&damaged).unwrap().slots[6].checksum_ok);
        assert_eq!(
            detect_location(&damaged, Some(&before)).as_deref(),
            Some("Limgrave")
        );
    }
}
