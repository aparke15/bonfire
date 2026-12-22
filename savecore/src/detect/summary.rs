//! The load menu's character summaries. FromSoftware's games keep them in
//! one block of the save, the menu block: usually an in-use flag per slot,
//! then a summary per slot with the character's play time and the place-name
//! ID of where it is. The games differ in where these are (see [`Layout`]).

use crate::snapshot::PlayTimes;

/// Every game here has 10 character slots.
pub(crate) const SLOT_COUNT: usize = 10;

/// Where a game keeps the summaries, as offsets into its menu block's data.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Layout {
    /// Which slots the load menu lists.
    pub in_use: InUse,
    /// The first slot's summary.
    pub first: usize,
    /// Each summary's size; the next slot's follows.
    pub len: usize,
    /// In a summary: the play time in seconds, a u32.
    pub seconds_played: usize,
    /// In a summary: the place-name ID of where the character is, a u32.
    pub place_id: usize,
}

/// How a game marks the slots in use.
#[derive(Debug, Clone, Copy)]
pub(crate) enum InUse {
    /// One flag per slot, a byte each, from this offset.
    Flags(usize),
    /// A flag in each summary, a u16 at this offset: Dark Souls II's.
    InSummary(usize),
}

/// A slot's play time, which tells which character was played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlayTime {
    /// The load menu lists the slot.
    pub in_use: bool,
    /// The game counts it only while the character is loaded.
    pub seconds_played: u32,
}

/// One slot's summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Summary {
    pub play_time: PlayTime,
    pub place_id: u32,
}

/// A menu block's summaries, one per slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Menu {
    pub slots: Vec<Summary>,
}

impl Layout {
    /// The summaries in a menu block's `data`, or `None` when it's too short
    /// to hold them.
    pub fn read(&self, data: &[u8]) -> Option<Menu> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
        let slots = (0..SLOT_COUNT)
            .map(|index| {
                let summary = self.first + index * self.len;
                let place_id = u32_at(summary + self.place_id)?;
                let in_use = match self.in_use {
                    InUse::Flags(flags) => *data.get(flags + index)? != 0,
                    InUse::InSummary(flag) => u16_at(summary + flag)? != 0,
                };
                Some(Summary {
                    play_time: PlayTime {
                        in_use,
                        seconds_played: u32_at(summary + self.seconds_played)?,
                    },
                    place_id,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Menu { slots })
    }
}

impl Menu {
    /// The slot of the character being played (see [`played_slot`]).
    /// `previous` holds the play times of the same file in the same
    /// account's previous snapshot of the game (see `take`).
    pub fn played(&self, previous: Option<&PlayTimes>) -> Option<usize> {
        played_slot(&self.play_times(), previous.map(previous_slots).as_deref())
    }

    /// The play times the game's next snapshot compares with these (see
    /// [`PlayTimes`]).
    pub fn recorded(&self) -> PlayTimes {
        recorded(None, &self.play_times())
    }

    fn play_times(&self) -> Vec<PlayTime> {
        self.slots.iter().map(|slot| slot.play_time).collect()
    }
}

/// `slots` (one per slot) as the game's next snapshot compares with them,
/// with the account the file records when the game's detection compares it
/// too. A slot not in use has no play time: [`played_slot`] compares only
/// slots in use now, and one of those differs from a slot that wasn't, at
/// any play time.
pub(crate) fn recorded(steam_id64: Option<u64>, slots: &[PlayTime]) -> PlayTimes {
    PlayTimes {
        steam_id64,
        seconds_played: std::array::from_fn(|index| {
            let slot = slots.get(index)?;
            slot.in_use.then_some(slot.seconds_played)
        }),
    }
}

/// The slots `recorded` holds, as [`played_slot`] takes them.
pub(crate) fn previous_slots(recorded: &PlayTimes) -> Vec<PlayTime> {
    recorded
        .seconds_played
        .iter()
        .map(|seconds| PlayTime {
            in_use: seconds.is_some(),
            seconds_played: seconds.unwrap_or_default(),
        })
        .collect()
}

/// The slot of the character being played: of the in-use slots, the one
/// that changed since `previous` (the same account's slots in the game's
/// previous snapshot): its play time changed, or it's new, since a new
/// character is saved before any time is played. With no previous slots, or
/// no change, the one with the most play time (the first of equals). `None`
/// when no slot is in use, or when several changed, since then which was
/// played last is unknown: restoring an older save turns a character's play
/// time back, for one.
pub(crate) fn played_slot(current: &[PlayTime], previous: Option<&[PlayTime]>) -> Option<usize> {
    let in_use = || current.iter().enumerate().filter(|(_, slot)| slot.in_use);
    if let Some(previous) = previous {
        let mut changed = in_use().filter(|&(index, slot)| previous.get(index) != Some(slot));
        match (changed.next(), changed.next()) {
            (Some((index, _)), None) => return Some(index),
            (Some(_), Some(_)) => return None,
            (None, _) => {}
        }
    }
    in_use()
        .rev()
        .max_by_key(|(_, slot)| slot.seconds_played)
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(times: &[(bool, u32)]) -> Vec<PlayTime> {
        times
            .iter()
            .map(|&(in_use, seconds_played)| PlayTime {
                in_use,
                seconds_played,
            })
            .collect()
    }

    #[test]
    fn the_played_character_is_the_one_whose_play_time_changed() {
        let before = slots(&[(true, 500), (true, 100), (false, 0), (true, 100)]);
        let after = slots(&[(true, 500), (true, 100), (false, 0), (true, 173)]);
        assert_eq!(played_slot(&after, Some(&before)), Some(3));
        // No change, or no previous snapshot: the most played, the first of
        // equals.
        assert_eq!(played_slot(&before, Some(&before)), Some(0));
        assert_eq!(played_slot(&after, None), Some(0));
        let tied = slots(&[(false, 900), (true, 100), (true, 100)]);
        assert_eq!(played_slot(&tied, None), Some(1));
        // Several changed: which was played last is unknown.
        let both = slots(&[(true, 501), (true, 100), (false, 0), (true, 173)]);
        assert_eq!(played_slot(&both, Some(&before)), None);
        // A new character counts as played, as Dark Souls Remastered saves
        // one at 0 seconds in the Northern Undead Asylum.
        let created = slots(&[(true, 500), (true, 100), (true, 0), (true, 100)]);
        assert_eq!(played_slot(&created, Some(&before)), Some(2));
        let restored = slots(&[(true, 500), (true, 90), (true, 0), (true, 100)]);
        assert_eq!(played_slot(&restored, Some(&before)), None);
        // A slot that's no longer in use doesn't count, and none in use
        // gives none.
        let emptied = slots(&[(true, 500), (false, 0), (false, 0), (true, 100)]);
        assert_eq!(played_slot(&emptied, Some(&before)), Some(0));
        assert_eq!(played_slot(&slots(&[(false, 9)]), None), None);
    }

    #[test]
    fn recorded_play_times_tell_the_played_character_as_the_slots_do() {
        // Slot 2 isn't in use before, with or without play time, and its
        // play time is the same as after or not.
        let before = [
            slots(&[(true, 500), (true, 100), (false, 0), (true, 100)]),
            slots(&[(true, 500), (true, 100), (false, 60), (true, 100)]),
            slots(&[(true, 500), (true, 100), (false, 9), (false, 100)]),
            slots(&[(false, 500), (false, 100), (false, 0), (false, 0)]),
        ];
        let after = [
            slots(&[(true, 500), (true, 100), (false, 0), (true, 173)]),
            slots(&[(true, 500), (true, 100), (true, 0), (true, 100)]),
            slots(&[(true, 500), (true, 100), (true, 60), (true, 100)]),
            slots(&[(true, 500), (true, 100), (true, 9), (false, 100)]),
            slots(&[(true, 501), (true, 100), (false, 60), (true, 173)]),
            slots(&[(true, 500), (false, 100), (false, 0), (true, 100)]),
            slots(&[(false, 500), (false, 100), (false, 0), (false, 0)]),
        ];
        for before in &before {
            let recorded = recorded(Some(7), before);
            assert_eq!(recorded.steam_id64, Some(7));
            assert_eq!(recorded.seconds_played[4..], [None; 6]);
            for after in after.iter().chain([before]) {
                assert_eq!(
                    played_slot(after, Some(&previous_slots(&recorded))),
                    played_slot(after, Some(before)),
                    "{before:?} → {after:?}"
                );
            }
        }
    }

    #[test]
    fn a_layout_reads_every_slot_or_nothing() {
        let layout = Layout {
            in_use: InUse::Flags(0),
            first: 0x10,
            len: 0x10,
            seconds_played: 0,
            place_id: 4,
        };
        let mut data = vec![0u8; layout.first + SLOT_COUNT * layout.len];
        for (slot, seconds) in [500u32, 173].into_iter().enumerate() {
            data[slot] = 1;
            let at = layout.first + slot * layout.len;
            data[at..at + 4].copy_from_slice(&seconds.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&(1000 + slot as u32).to_le_bytes());
        }
        let menu = layout.read(&data).unwrap();
        assert_eq!(menu.slots[1].place_id, 1001);
        assert_eq!(menu.played(None), Some(0));
        // Too short to hold the last slot's place ID.
        let last_place = layout.first + (SLOT_COUNT - 1) * layout.len + layout.place_id;
        assert_eq!(layout.read(&data[..last_place + 3]), None);
    }
}
