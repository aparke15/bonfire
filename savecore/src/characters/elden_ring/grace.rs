//! The Site of Grace where an Elden Ring character last rested.
//!
//! A slot's data records it as `last_rested_grace`: the grace's entity ID
//! plus 1000, 13 bytes before the event flags. The data before it varies in
//! length (the gaitem map, projectiles, regions, menu and tutorial data,
//! sized by the slot's version), so the value's offset moves between slots
//! and between saves of one character. Rather than walk all of that,
//! [`last_rested`] scans the slot for the place where the layout around the
//! value fits (findings: issue #56):
//!
//! 1. value − 1000 is shaped like a grace's entity ID (`is_grace_shaped`);
//! 2. the u32 just before it, `character_type_online`, is 8;
//! 3. the event flags, `0x1BF99F` bytes from 13 bytes after the value, end
//!    with their 0 terminator.
//!
//! In real saves exactly one place fits. None, or more than one, gives no
//! grace: no location is better than a wrong one.
//!
//! Names come from `names::GRACES`, our own table generated from the
//! game's data by `scripts/elden-ring-graces.py`.

mod names;

use super::{SLOT_COUNT, check, slot_data};
use crate::locations;

/// The save stores a grace's entity ID plus this.
const STORED_OFFSET: u32 = 1000;
/// `character_type_online`, just before the value.
const CHARACTER_TYPE_ONLINE: [u8; 4] = 8u32.to_le_bytes();
/// From the value to the event flags: the value, `not_alone` (u8), a timer
/// (u32) and an unknown u32.
const TO_EVENT_FLAGS: usize = 4 + 1 + 4 + 4;
const EVENT_FLAGS_LEN: usize = 0x1B_F99F;
/// From the value to the event flags' 0 terminator.
const TO_TERMINATOR: usize = TO_EVENT_FLAGS + EVENT_FLAGS_LEN;

/// A Site of Grace, as a save records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grace {
    /// BonfireWarpParam's `bonfireEntityId`.
    pub entity_id: u32,
    /// The grace's English name, when our table has the ID (a modded grace
    /// may not be there).
    pub name: Option<&'static str>,
}

/// The grace the character in slot `index` (0-based) of the save `bytes`
/// last rested at. `None` when the slot data doesn't say so unambiguously
/// (an empty slot, a layout we don't recognise) or `bytes` isn't an Elden
/// Ring save.
///
/// Reads only that slot, at most its first ~0.8 MB: cheap enough to run on
/// every new snapshot for the character being played.
pub fn last_rested(bytes: &[u8], index: usize) -> Option<Grace> {
    if index >= SLOT_COUNT || check(bytes).is_err() {
        return None;
    }
    let entity_id = scan(&bytes[slot_data(index)])?;
    Some(Grace {
        entity_id,
        name: name(entity_id),
    })
}

/// The location to record for the character in slot `index`, given the
/// region its profile summary names: "Region — Grace" when both are known,
/// otherwise whichever is. An unknown grace (none found, or an ID our table
/// doesn't name) leaves the region.
pub fn location(bytes: &[u8], index: usize, region: Option<&str>) -> Option<String> {
    let grace = last_rested(bytes, index).and_then(|grace| grace.name);
    compose(region, grace)
}

fn compose(region: Option<&str>, grace: Option<&str>) -> Option<String> {
    let region = locations::normalize(region);
    let grace = locations::normalize(grace);
    match (region, grace) {
        // A dungeon's grace often carries the dungeon's name.
        (Some(region), Some(grace)) if locations::same_name(&region, &grace) => Some(region),
        (Some(region), Some(grace)) => Some(format!("{region} — {grace}")),
        (region, grace) => region.or(grace),
    }
}

/// The English name of the grace with this entity ID.
fn name(entity_id: u32) -> Option<&'static str> {
    names::GRACES
        .binary_search_by_key(&entity_id, |(id, _)| *id)
        .ok()
        .map(|found| names::GRACES[found].1)
}

/// Whether `entity_id` can be a grace's: the last four digits are
/// 1950–1999, after a map number. Numbered maps `mAA_BB` (legacy dungeons,
/// caves, catacombs, the DLC's dungeons) give `AABB19xx`; open-world tiles
/// give `10XXZZ19xx` (`m60_XX_ZZ`) and, in the DLC, `20XXZZ19xx`
/// (`m61_XX_ZZ`).
fn is_grace_shaped(entity_id: u32) -> bool {
    (1950..=1999).contains(&(entity_id % 10_000))
        && matches!(
            entity_id,
            10_000_000..=99_999_999 | 1_000_000_000..=1_099_999_999 | 2_000_000_000..=2_099_999_999
        )
}

/// The entity ID of the one grace in `slot` (a slot's data) that fits the
/// layout around `last_rested_grace`, if exactly one does.
fn scan(slot: &[u8]) -> Option<u32> {
    find(slot).map(|(_, entity_id)| entity_id)
}

/// [`scan`], with where in `slot` the value is.
fn find(slot: &[u8]) -> Option<(usize, u32)> {
    // The terminator has to be inside the slot, which bounds the scan.
    let end = slot.len().checked_sub(TO_TERMINATOR)?;
    let mut found = None;
    // Every value starting before `end` that has `character_type_online`
    // just before it, in order. `find_iter` skips overlapping matches, but
    // 8 0 0 0 can't overlap itself, so these are all of them.
    let values = memchr::memmem::find_iter(&slot[..end], &CHARACTER_TYPE_ONLINE)
        .map(|before| before + CHARACTER_TYPE_ONLINE.len())
        .filter(|at| *at < end);
    for at in values {
        let value = u32::from_le_bytes(slot[at..at + 4].try_into().expect("4 bytes"));
        let Some(entity_id) = value
            .checked_sub(STORED_OFFSET)
            .filter(|entity_id| is_grace_shaped(*entity_id))
        else {
            continue;
        };
        if slot[at + TO_TERMINATOR] != 0 {
            continue;
        }
        if found.replace((at, entity_id)).is_some() {
            return None;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A save from `savecore/testdata/elden-ring` (see its README).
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

    /// Where slot `index`'s `last_rested_grace` is in `bytes`.
    fn value_at(bytes: &[u8], index: usize) -> usize {
        slot_data(index).start + find(&bytes[slot_data(index)]).unwrap().0
    }

    /// Slot data with one `last_rested_grace` holding `entity_id` at `at`.
    fn slot_with(entity_id: u32, at: usize) -> Vec<u8> {
        let mut slot = vec![0u8; slot_data(0).len()];
        plant(&mut slot, entity_id, at);
        slot
    }

    fn plant(slot: &mut [u8], entity_id: u32, at: usize) {
        slot[at - 4..at].copy_from_slice(&CHARACTER_TYPE_ONLINE);
        slot[at..at + 4].copy_from_slice(&(entity_id + STORED_OFFSET).to_le_bytes());
    }

    /// [`find`] as it was before it used `memmem` (#130), checking every
    /// offset: what `find` has to agree with.
    fn find_byte_by_byte(slot: &[u8]) -> Option<(usize, u32)> {
        let end = slot.len().checked_sub(TO_TERMINATOR)?;
        let mut found = None;
        for at in CHARACTER_TYPE_ONLINE.len()..end {
            if slot[at - 4..at] != CHARACTER_TYPE_ONLINE {
                continue;
            }
            let value = u32::from_le_bytes(slot[at..at + 4].try_into().expect("4 bytes"));
            let Some(entity_id) = value
                .checked_sub(STORED_OFFSET)
                .filter(|entity_id| is_grace_shaped(*entity_id))
            else {
                continue;
            };
            if slot[at + TO_TERMINATOR] != 0 {
                continue;
            }
            if found.replace((at, entity_id)).is_some() {
                return None;
            }
        }
        found
    }

    /// xorshift64: the same noise on every run.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    #[test]
    fn finds_the_graces_in_the_fixture_readme() {
        let save = fixture("locations.sl2");
        let found: Vec<_> = (0..SLOT_COUNT)
            .map(|index| last_rested(&save, index).map(|grace| (grace.entity_id, grace.name)))
            .collect();
        assert_eq!(
            found,
            [
                Some((11101950, Some("Table of Lost Grace"))),
                Some((21011954, Some("Dark Chamber Entrance"))),
                Some((1043531951, Some("Outer Wall Battleground"))),
                Some((13001956, Some("Dragon Temple"))),
                Some((10001957, Some("Secluded Cell"))),
                Some((1052531950, Some("Foot of the Forge"))),
                Some((1043371950, Some("Agheel Lake North"))),
                Some((1042361951, Some("The First Step"))),
                // Empty slots.
                None,
                None,
            ]
        );
    }

    #[test]
    fn several_candidates_give_no_grace() {
        let mut save = fixture("locations.sl2");
        let at = value_at(&save, 0);
        // Another value that passes every check, in the event flags after
        // the real one: the fixture zeroes everything after the flags, so its
        // terminator check passes too.
        let mut slot = save[slot_data(0)].to_vec();
        plant(&mut slot, 1043371950, at - slot_data(0).start + 0x100);
        save[slot_data(0)].copy_from_slice(&slot);
        assert_eq!(last_rested(&save, 0), None);
        assert_eq!(last_rested(&save, 1).unwrap().entity_id, 21011954);

        let mut slot = slot_with(10001950, 0x3_0000);
        assert_eq!(scan(&slot), Some(10001950));
        plant(&mut slot, 10001950, 0x3_1000);
        assert_eq!(scan(&slot), None, "even when both are the same grace");
    }

    #[test]
    fn zero_candidates_give_no_grace() {
        assert_eq!(scan(&vec![0u8; slot_data(0).len()]), None);
        assert_eq!(scan(&[]), None);
        let save = fixture("locations.sl2");
        assert_eq!(last_rested(&save, 9), None);
        // Each check on its own rules out the real value.
        for index in 0..8 {
            let at = value_at(&save, index);
            let original = save[slot_data(index)].to_vec();
            let offset = at - slot_data(index).start;

            let mut slot = original.clone();
            slot[offset - 4] = 0;
            assert_eq!(scan(&slot), None, "slot {index}: character_type_online");

            let mut slot = original.clone();
            slot[offset + TO_TERMINATOR] = 1;
            assert_eq!(scan(&slot), None, "slot {index}: terminator");

            let mut slot = original.clone();
            slot[offset..offset + 4].copy_from_slice(&123_456u32.to_le_bytes());
            assert_eq!(scan(&slot), None, "slot {index}: shape");
        }
    }

    #[test]
    fn the_value_can_sit_anywhere_the_terminator_fits() {
        let len = slot_data(0).len();
        for at in [4, 0x365BF, 0x365CF, 0x36481, len - TO_TERMINATOR - 1] {
            assert_eq!(scan(&slot_with(21011954, at)), Some(21011954), "{at:#x}");
        }
        // A value whose terminator would be past the slot's end isn't read.
        assert_eq!(scan(&slot_with(21011954, len - TO_TERMINATOR)), None);
        // Values below 1000 don't wrap around.
        let mut slot = vec![0u8; len];
        slot[0x100 - 4..0x100].copy_from_slice(&CHARACTER_TYPE_ONLINE);
        slot[0x100..0x104].copy_from_slice(&999u32.to_le_bytes());
        assert_eq!(scan(&slot), None);
    }

    /// `find` takes `find_iter`'s matches, which never overlap. That finds
    /// every `character_type_online` only because one can't start inside
    /// another.
    #[test]
    fn character_type_online_cannot_overlap_itself() {
        let pattern = CHARACTER_TYPE_ONLINE;
        for shift in 1..pattern.len() {
            assert_ne!(
                pattern[shift..],
                pattern[..pattern.len() - shift],
                "{shift}"
            );
        }
    }

    #[test]
    fn finds_what_the_byte_by_byte_scan_found() {
        let save = fixture("locations.sl2");
        for index in 0..SLOT_COUNT {
            let slot = &save[slot_data(index)];
            assert_eq!(find(slot), find_byte_by_byte(slot), "slot {index}");
        }

        // Short scans full of near misses: 8s and 0s everywhere, values
        // planted anywhere one could start (and one past), some terminators
        // set. `memmem` searches a few dozen bytes differently from more, so
        // the scans run from 0 bytes to about 4 KB.
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        let graces = [11101950, 21011954, 1043531951, 2054391950];
        let (mut none, mut one) = (0, 0);
        for case in 0..1_500 {
            let end = if case % 2 == 0 {
                rng.below(64)
            } else {
                64 + rng.below(4_000)
            };
            let mut slot = vec![0u8; end + TO_TERMINATOR];
            // The value read at the last offset ends 3 bytes past `end`.
            let read = (end + 3).min(slot.len());
            for byte in &mut slot[..read] {
                *byte = [0, 0, 8, 8, 1, 0xFF][rng.below(6)];
            }
            for byte in &mut slot[TO_TERMINATOR..] {
                if rng.below(4) == 0 {
                    *byte = 1;
                }
            }
            if end >= 4 {
                for _ in 0..rng.below(4) {
                    let at = 4 + rng.below(end - 3);
                    plant(&mut slot, graces[rng.below(graces.len())], at);
                }
            }
            let found = find(&slot);
            assert_eq!(found, find_byte_by_byte(&slot), "case {case}, end {end}");
            if found.is_some() {
                one += 1;
            } else {
                none += 1;
            }
        }
        // Both outcomes came up plenty.
        assert!(none > 300 && one > 300, "{none} none, {one} found");
    }

    #[test]
    fn grace_shapes() {
        for grace in [
            10001950, 11101950, 21011954, 1043531951, 2054391950, 30001999,
        ] {
            assert!(is_grace_shaped(grace), "{grace}");
        }
        for other in [
            0,
            1950,
            4001950,
            10001949,
            10002000,
            1110001950,
            3043531951,
            999_999_999,
        ] {
            assert!(!is_grace_shaped(other), "{other}");
        }
    }

    #[test]
    fn the_table_is_sorted_and_every_grace_in_it_passes_the_scan() {
        assert!(names::GRACES.len() >= 400, "{}", names::GRACES.len());
        assert!(
            names::GRACES.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "sorted, no repeats"
        );
        for (entity_id, name) in names::GRACES {
            assert!(is_grace_shaped(*entity_id), "{entity_id} {name}");
            assert!(
                !name.is_empty() && name.trim() == *name,
                "{entity_id} {name:?}"
            );
        }
        // The owner confirmed these (issue #58).
        assert_eq!(name(21011954), Some("Dark Chamber Entrance"));
        assert_eq!(name(1043531951), Some("Outer Wall Battleground"));
        assert_eq!(name(1052531950), Some("Foot of the Forge"));
        assert_eq!(name(1043371950), Some("Agheel Lake North"));
    }

    #[test]
    fn an_unknown_grace_falls_back_to_the_region() {
        // Shaped like a grace, but not one of the game's (a mod's, say).
        let modded = 1099991999;
        assert_eq!(name(modded), None);
        assert_eq!(scan(&slot_with(modded, 0x3_0000)), Some(modded));

        let save = fixture("locations.sl2");
        let mut moved = save.clone();
        let at = value_at(&moved, 6);
        moved[at..at + 4].copy_from_slice(&(modded + STORED_OFFSET).to_le_bytes());
        assert_eq!(
            last_rested(&moved, 6),
            Some(Grace {
                entity_id: modded,
                name: None
            })
        );
        assert_eq!(
            location(&moved, 6, Some("Limgrave")).as_deref(),
            Some("Limgrave")
        );
        assert_eq!(
            location(&save, 6, Some("Limgrave")).as_deref(),
            Some("Limgrave — Agheel Lake North")
        );
        // No grace found: the region; nothing known: no location.
        assert_eq!(
            location(&save, 9, Some("Limgrave")).as_deref(),
            Some("Limgrave")
        );
        assert_eq!(location(&save, 9, None), None);
        assert_eq!(
            location(b"not a save", 0, Some("Limgrave")).as_deref(),
            Some("Limgrave")
        );
    }

    #[test]
    fn composes_region_and_grace() {
        assert_eq!(
            compose(Some("Capital Outskirts"), Some("Outer Wall Battleground")).as_deref(),
            Some("Capital Outskirts — Outer Wall Battleground")
        );
        assert_eq!(
            compose(Some(" Limgrave "), None).as_deref(),
            Some("Limgrave")
        );
        assert_eq!(
            compose(None, Some("Agheel Lake North")).as_deref(),
            Some("Agheel Lake North")
        );
        assert_eq!(compose(Some(""), Some("")), None);
        assert_eq!(compose(None, None), None);
        assert_eq!(
            compose(Some("Stormfoot Catacombs"), Some("stormfoot catacombs")).as_deref(),
            Some("Stormfoot Catacombs")
        );
    }

    #[test]
    fn rejects_other_files_and_missing_slots() {
        let save = fixture("locations.sl2");
        assert_eq!(last_rested(&save, SLOT_COUNT), None);
        assert_eq!(last_rested(b"not a save", 0), None);
        assert_eq!(last_rested(&save[..save.len() - 1], 0), None);
    }

    /// The scan runs on every new snapshot, for the played character: one
    /// 2.5 MB slot. Well under a millisecond optimized; this bound leaves
    /// room for unoptimized test builds on slow machines.
    #[test]
    fn scanning_a_slot_is_fast() {
        let save = fixture("locations.sl2");
        let slowest = (0..SLOT_COUNT)
            .map(|index| {
                let started = Instant::now();
                std::hint::black_box(last_rested(std::hint::black_box(&save), index));
                started.elapsed()
            })
            .max()
            .unwrap();
        assert!(slowest < Duration::from_millis(250), "{slowest:?}");
    }
}
