//! The load menu's character summaries. FromSoftware's games keep them in
//! one block of the save, the menu block: the account's SteamID64, an
//! in-use flag per slot, then a summary per slot with the character's play
//! time and the place-name ID of where it is. The games differ in where
//! these are (see [`Layout`]).

/// Every game here has 10 character slots.
pub(crate) const SLOT_COUNT: usize = 10;

/// Where a game keeps the summaries, as offsets into its menu block's data.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Layout {
    /// The account's SteamID64, a u64.
    pub steam_id: usize,
    /// One in-use flag per slot, a byte each.
    pub in_use: usize,
    /// The first slot's summary.
    pub first: usize,
    /// Each summary's size; the next slot's follows.
    pub len: usize,
    /// In a summary: the play time in seconds, a u32.
    pub seconds_played: usize,
    /// In a summary: the place-name ID of where the character is, a u32.
    pub place_id: usize,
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
    pub steam_id64: u64,
    pub slots: Vec<Summary>,
}

impl Layout {
    /// The summaries in a menu block's `data`, or `None` when it's too short
    /// to hold them.
    pub fn read(&self, data: &[u8]) -> Option<Menu> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let steam_id64 = u64::from_le_bytes(
            data.get(self.steam_id..self.steam_id + 8)?
                .try_into()
                .ok()?,
        );
        let slots = (0..SLOT_COUNT)
            .map(|index| {
                let summary = self.first + index * self.len;
                Some(Summary {
                    play_time: PlayTime {
                        in_use: *data.get(self.in_use + index)? != 0,
                        seconds_played: u32_at(summary + self.seconds_played)?,
                    },
                    place_id: u32_at(summary + self.place_id)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Menu { steam_id64, slots })
    }
}

impl Menu {
    /// The slot of the character being played (see [`played_slot`]).
    /// `previous` is the menu block of the game's previous snapshot; another
    /// account's says nothing about this one's characters.
    pub fn played(&self, previous: Option<&Menu>) -> Option<usize> {
        let previous = previous
            .filter(|previous| previous.steam_id64 == self.steam_id64)
            .map(Menu::play_times);
        played_slot(&self.play_times(), previous.as_deref())
    }

    fn play_times(&self) -> Vec<PlayTime> {
        self.slots.iter().map(|slot| slot.play_time).collect()
    }
}

/// The slot of the character being played: of the in-use slots, the one
/// whose play time changed since `previous` (the same account's slots in the
/// game's previous snapshot). With no previous slots, or no change, the one
/// with the most play time (the first of equals). `None` when no slot is in
/// use, or when several changed, since then which was played last is unknown.
pub(crate) fn played_slot(current: &[PlayTime], previous: Option<&[PlayTime]>) -> Option<usize> {
    let in_use = || current.iter().enumerate().filter(|(_, slot)| slot.in_use);
    if let Some(previous) = previous {
        let mut changed = in_use().filter(|(index, slot)| {
            previous.get(*index).map(|before| before.seconds_played) != Some(slot.seconds_played)
        });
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
        // A slot that's no longer in use doesn't count, and none in use
        // gives none.
        let emptied = slots(&[(true, 500), (false, 0), (false, 0), (true, 100)]);
        assert_eq!(played_slot(&emptied, Some(&before)), Some(0));
        assert_eq!(played_slot(&slots(&[(false, 9)]), None), None);
    }

    #[test]
    fn another_account_s_previous_menu_is_ignored() {
        let layout = Layout {
            steam_id: 0,
            in_use: 8,
            first: 0x20,
            len: 0x10,
            seconds_played: 0,
            place_id: 4,
        };
        let menu = |steam_id64: u64, seconds: [u32; 2]| {
            let mut data = vec![0u8; layout.first + SLOT_COUNT * layout.len];
            data[..8].copy_from_slice(&steam_id64.to_le_bytes());
            for (slot, seconds) in seconds.into_iter().enumerate() {
                data[layout.in_use + slot] = 1;
                let at = layout.first + slot * layout.len;
                data[at..at + 4].copy_from_slice(&seconds.to_le_bytes());
                data[at + 4..at + 8].copy_from_slice(&(1000 + slot as u32).to_le_bytes());
            }
            layout.read(&data).unwrap()
        };
        let current = menu(1, [500, 173]);
        assert_eq!(current.slots[1].place_id, 1001);
        assert_eq!(current.played(Some(&menu(1, [500, 100]))), Some(1));
        // Another account's slot 1 changing says nothing: the most played.
        assert_eq!(current.played(Some(&menu(2, [500, 100]))), Some(0));
        // Too short to hold the last slot's place ID.
        let last_place = layout.first + (SLOT_COUNT - 1) * layout.len + layout.place_id;
        let mut short = vec![0u8; last_place + 3];
        short[layout.in_use] = 1;
        assert_eq!(layout.read(&short), None);
    }
}
