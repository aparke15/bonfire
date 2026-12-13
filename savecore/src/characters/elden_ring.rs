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
//!   at `+0x22`.
//! - More entries after that (the game's regulation), left alone.
//!
//! The game rejects a file whose MD5s don't match. A slot's data also
//! records the owner's SteamID64; a character moved to another account's
//! save gets the new ID, or the game won't load it.
//!
//! Offsets match the community's documentation of the format and
//! established save tools.

use anyhow::{bail, ensure};
use md5::{Digest, Md5};

pub const SLOT_COUNT: usize = 10;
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
    /// The slot's data matches its MD5.
    pub checksum_ok: bool,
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
    check(bytes)?;
    let slots = (0..SLOT_COUNT)
        .map(|index| {
            let summary = &bytes[profile(index)];
            let units = summary[..NAME_UNITS * 2]
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|unit| *unit != 0)
                .collect::<Vec<_>>();
            let name = String::from_utf16(&units)
                .ok()
                .filter(|name| !name.trim().is_empty());
            Slot {
                index,
                active: bytes[active_flag(index)] != 0,
                name,
                level: u32::from_le_bytes(
                    summary[LEVEL_OFFSET..LEVEL_OFFSET + 4]
                        .try_into()
                        .expect("4 bytes"),
                ),
                checksum_ok: md5(&bytes[slot_data(index)]) == bytes[slot_md5(index)],
            }
        })
        .collect();
    Ok(SaveInfo {
        steam_id64: steam_id64(bytes)?,
        slots,
        general_checksum_ok: md5(&bytes[general_data()]) == bytes[general_md5()],
    })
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

    /// Real saves from `savecore/testdata/elden-ring` (see its README), with
    /// the owner's SteamID replaced by this one.
    const FIXTURE_ID: u64 = 76_561_197_960_265_729;

    fn fixture(name: &str) -> Vec<u8> {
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
}
