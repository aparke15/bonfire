//! Moving characters between saves of FromSoftware's games, which keep them
//! alike. A save is a BND4 container of fixed-size entries: the 10 character
//! slots (one entry each, or two in Dark Souls II), the menu block, and more
//! entries, left alone. The menu block's data holds the in-use flags and
//! load-menu summaries of the slots (see [`summary::Layout`]), and in some
//! games the account's SteamID64. Every entry has an MD5, and the game
//! rejects a file whose MD5s don't match.
//!
//! The entries are stored plain at fixed offsets ([`Plain`]: Elden Ring,
//! Sekiro) or encrypted ([`Encrypted`]: the Dark Souls games).
//!
//! A game that records the account's SteamID64 in the menu block also
//! records it in each slot's data, at a place that depends on the
//! character: a character moved to another account's save gets the new ID,
//! or the game won't load it. In an encrypted save, the slot's entries are
//! decrypted for that and encrypted again. Dark Souls Remastered and Dark
//! Souls II record no account in a slot's data.

use crate::detect::{
    sl2,
    summary::{self, InUse, SLOT_COUNT},
};
use anyhow::{Context as _, anyhow, bail, ensure};
use md5::{Digest, Md5};
use std::{borrow::Cow, ops::Range};

const MD5_LEN: usize = 0x10;
/// A name's most UTF-16 code units; a shorter one ends with a 0.
const NAME_UNITS: usize = 16;

/// Where a game's save keeps what moving characters needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SaveLayout {
    /// The save, for errors: "an Elden Ring save".
    pub what: &'static str,
    /// How the names of the files that hold characters end, in lowercase.
    pub extensions: &'static [&'static str],
    /// How the entries are stored.
    pub container: Container,
    /// In the menu block's data: the account's SteamID64, in games that
    /// record it there and in each slot's data.
    pub steam_id: Option<usize>,
    /// In the menu block's data: the in-use flags and the summaries.
    pub summaries: summary::Layout,
    /// In a summary: the character's name, 16 UTF-16 code units at most,
    /// when the load menu shows one.
    pub name: Option<usize>,
    /// In a summary: the character's level, when the load menu shows one.
    pub level: Option<Level>,
    /// The name of the place a summary says the character is, if known.
    pub place: fn(&[u8]) -> Option<&'static str>,
}

/// Where a summary keeps the level, and how wide it is.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Level {
    U16(usize),
    U32(usize),
}

/// How a save stores its entries.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Container {
    Plain(Plain),
    Encrypted(Encrypted),
}

/// Elden Ring's and Sekiro's entries: at fixed offsets, each an MD5 of its
/// data followed by the data, unencrypted. The slots start at `0x300`, and
/// the menu block follows them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plain {
    /// The size of each slot's data, after its MD5.
    pub slot_len: usize,
    /// The size of the menu block's data, after its MD5.
    pub menu_len: usize,
}

/// The Dark Souls games' entries: an encrypted `.sl2` container (see
/// [`sl2`]). The menu block's offsets count from its length field.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Encrypted {
    /// The game's save key.
    pub key: [u8; 16],
    /// The menu block's entry.
    pub menu: usize,
    /// Slot `i`'s entries: `i` plus each of these.
    pub slot_entries: &'static [usize],
}

/// A character slot, as the load menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slot {
    /// 0-based.
    pub index: usize,
    /// The load menu lists the slot.
    pub active: bool,
    pub name: Option<String>,
    pub level: Option<u32>,
    pub seconds_played: u32,
    /// Where the character is, for an active slot whose place is known.
    pub place: Option<&'static str>,
    /// The slot's data matches its MD5.
    pub checksum_ok: bool,
}

impl Slot {
    /// The character, for messages: its name, or which slot it's in.
    fn who(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("the character in slot {}", self.index + 1))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveInfo {
    /// `None` in games that don't record the account (see [`SaveLayout`]).
    pub steam_id64: Option<u64>,
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyReport {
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

/// Bytes to write into a save, at a range of it.
type Write = (Range<usize>, Vec<u8>);

impl Plain {
    /// Slot `index`'s MD5, in the file.
    pub const fn slot_md5(&self, index: usize) -> Range<usize> {
        let start = 0x300 + index * (MD5_LEN + self.slot_len);
        start..start + MD5_LEN
    }

    /// Slot `index`'s data, in the file.
    pub const fn slot_data(&self, index: usize) -> Range<usize> {
        let start = self.slot_md5(index).end;
        start..start + self.slot_len
    }

    /// The menu block's MD5, right after the last slot.
    pub const fn menu_md5(&self) -> Range<usize> {
        self.slot_md5(SLOT_COUNT)
    }

    /// The menu block's data, in the file.
    pub const fn menu_data(&self) -> Range<usize> {
        let start = self.menu_md5().end;
        start..start + self.menu_len
    }

    /// The smallest file that holds the slots and the menu block.
    pub const fn min_len(&self) -> usize {
        self.menu_data().end
    }

    /// Whether `bytes` could be `what`, a save laid out this way: a BND4
    /// container that holds the slots and the menu block.
    pub fn check(&self, bytes: &[u8], what: &str) -> anyhow::Result<()> {
        ensure!(bytes.starts_with(b"BND4"), "not {what} (no BND4 header)");
        ensure!(
            bytes.len() >= self.min_len(),
            "not {what} ({} bytes, expected at least {})",
            bytes.len(),
            self.min_len()
        );
        Ok(())
    }
}

impl Level {
    /// The level in `summary`.
    fn read(self, summary: &[u8]) -> u32 {
        match self {
            Level::U16(at) => u16::from_le_bytes([summary[at], summary[at + 1]]).into(),
            Level::U32(at) => u32_at(summary, at),
        }
    }
}

impl Encrypted {
    /// Slot `index`'s entries.
    fn entries(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        self.slot_entries.iter().map(move |first| first + index)
    }
}

impl SaveLayout {
    /// Slot `index`'s summary, in the menu block's data.
    pub const fn summary(&self, index: usize) -> Range<usize> {
        let start = self.summaries.first + index * self.summaries.len;
        start..start + self.summaries.len
    }

    /// The menu block's data, when `bytes` is this game's save and the
    /// block matches its MD5.
    pub fn menu<'a>(&self, bytes: &'a [u8]) -> Option<Cow<'a, [u8]>> {
        self.checked_menu(bytes, "its").ok()
    }

    /// The menu block's data, or why it can't be read: the file isn't this
    /// game's save, or the block fails its MD5. `whose` names the save in
    /// the second error: "the source save's".
    fn checked_menu<'a>(&self, bytes: &'a [u8], whose: &str) -> anyhow::Result<Cow<'a, [u8]>> {
        let damaged = || {
            anyhow!(
                "{whose} menu block fails its checksum: the save is damaged, or isn't {}",
                self.what
            )
        };
        match &self.container {
            Container::Plain(plain) => {
                plain.check(bytes, self.what)?;
                let data = &bytes[plain.menu_data()];
                ensure!(md5(data) == bytes[plain.menu_md5()], damaged());
                Ok(Cow::Borrowed(data))
            }
            Container::Encrypted(encrypted) => {
                let entry =
                    sl2::entry(bytes, encrypted.menu).ok_or_else(|| self.not_this_save())?;
                ensure!(sl2::md5_ok(entry), damaged());
                // Another game's key doesn't decrypt to the games' layout.
                let data =
                    sl2::decrypt(entry, &encrypted.key).ok_or_else(|| self.not_this_save())?;
                Ok(Cow::Owned(data))
            }
        }
    }

    fn not_this_save(&self) -> anyhow::Error {
        anyhow!("not {}", self.what)
    }

    /// The menu block's data and the slots it describes, without checking
    /// the slots' data: every `checksum_ok` is false.
    fn parse<'a>(&self, bytes: &'a [u8], whose: &str) -> anyhow::Result<(Cow<'a, [u8]>, SaveInfo)> {
        let menu = self.checked_menu(bytes, whose)?;
        let steam_id64 = match self.steam_id {
            Some(at) => {
                let id = menu.get(at..at + 8).ok_or_else(|| self.not_this_save())?;
                Some(u64::from_le_bytes(id.try_into().expect("8 bytes")))
            }
            None => None,
        };
        let summaries = self
            .summaries
            .read(&menu)
            .context("the menu block is too small for its summaries")?;
        let slots = summaries
            .slots
            .iter()
            .enumerate()
            .map(|(index, summary)| {
                let bytes = menu
                    .get(self.summary(index))
                    .context("the menu block is too small for its summaries")?;
                let active = summary.play_time.in_use;
                Ok(Slot {
                    index,
                    active,
                    name: self.name.and_then(|at| name(&bytes[at..])),
                    level: self.level.map(|level| level.read(bytes)),
                    seconds_played: summary.play_time.seconds_played,
                    place: active.then(|| (self.place)(bytes)).flatten(),
                    checksum_ok: false,
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok((menu, SaveInfo { steam_id64, slots }))
    }

    /// Whether slot `index`'s data in `bytes` matches its MD5.
    pub fn slot_checksum_ok(&self, bytes: &[u8], index: usize) -> bool {
        match &self.container {
            Container::Plain(plain) => bytes
                .get(plain.slot_data(index))
                .is_some_and(|data| md5(data) == bytes[plain.slot_md5(index)]),
            Container::Encrypted(encrypted) => encrypted
                .entries(index)
                .all(|entry| sl2::entry(bytes, entry).is_some_and(sl2::md5_ok)),
        }
    }

    /// Reads the account and the 10 slots. A save whose menu block fails its
    /// MD5 is refused: its summaries can't be trusted, and the game rejects
    /// it.
    pub fn read(&self, bytes: &[u8]) -> anyhow::Result<SaveInfo> {
        let (_, mut info) = self.parse(bytes, "its")?;
        for slot in &mut info.slots {
            slot.checksum_ok = self.slot_checksum_ok(bytes, slot.index);
        }
        Ok(info)
    }

    /// Copies the character in `source`'s slot `from` into `target`'s slot
    /// `to`: the slot's data, its summary and its in-use flag. In games that
    /// record the account, the SteamID64 inside the copied data becomes
    /// `target`'s. The checksums are recomputed, and an encrypted menu block
    /// is encrypted again with its own IV. `source` and `target` may be the
    /// same save (read before writing). Nothing is written on an error.
    pub fn copy_character(
        &self,
        source: &[u8],
        from: usize,
        target: &mut [u8],
        to: usize,
    ) -> anyhow::Result<CopyReport> {
        check_index(from)?;
        check_index(to)?;
        // The summary comes from one menu block, and the other is written
        // back with a new MD5: neither may be damaged.
        let (source_menu, source_info) = self.parse(source, "the source save's")?;
        let (target_menu, target_info) = self.parse(target, "your save's")?;
        let mut menu = target_menu.into_owned();
        let slot = &source_info.slots[from];
        if !slot.active {
            bail!("slot {} of the source save is empty", from + 1);
        }
        if !self.slot_checksum_ok(source, from) {
            bail!(
                "slot {} of the source save fails its checksum (the save is damaged)",
                from + 1
            );
        }
        let replaced = target_info.slots[to]
            .active
            .then(|| target_info.slots[to].who());
        let steam_id_changed = match (source_info.steam_id64, target_info.steam_id64) {
            (Some(old), Some(new)) if old != new && old != 0 && new != 0 => Some((old, new)),
            _ => None,
        };

        // Everything to write is worked out first, so that an error writes
        // nothing.
        let (mut writes, steam_id_occurrences) =
            self.slot_writes(source, from, target, to, steam_id_changed)?;
        if steam_id_changed.is_some() && steam_id_occurrences == 0 {
            bail!(
                "couldn't find the source account's ID in the character's data, so it can't be moved to another account safely"
            );
        }
        menu[self.summary(to)].copy_from_slice(&source_menu[self.summary(from)]);
        // A flag in the summary comes along with it.
        if let InUse::Flags(flags) = self.summaries.in_use {
            menu[flags + to] = 1;
        }
        writes.push(self.menu_write(target, &menu)?);
        for (range, bytes) in writes {
            target[range].copy_from_slice(&bytes);
        }

        Ok(CopyReport {
            replaced,
            name: slot.name.clone(),
            steam_id_changed,
            steam_id_occurrences,
        })
    }

    /// What puts slot `from` of `source` into slot `to` of `target`, with
    /// `steam_id_changed`'s ID rewritten in its data, and how many times the
    /// ID was found.
    fn slot_writes(
        &self,
        source: &[u8],
        from: usize,
        target: &[u8],
        to: usize,
        steam_id_changed: Option<(u64, u64)>,
    ) -> anyhow::Result<(Vec<Write>, usize)> {
        match &self.container {
            Container::Plain(plain) => {
                let mut data = source[plain.slot_data(from)].to_vec();
                let occurrences = match steam_id_changed {
                    Some((old, new)) => {
                        replace_all(&mut data, &old.to_le_bytes(), &new.to_le_bytes())
                    }
                    None => 0,
                };
                let md5 = md5(&data).to_vec();
                Ok((
                    vec![(plain.slot_md5(to), md5), (plain.slot_data(to), data)],
                    occurrences,
                ))
            }
            Container::Encrypted(encrypted) => {
                let mut occurrences = 0;
                let writes = encrypted
                    .entries(from)
                    .zip(encrypted.entries(to))
                    .map(|(from_entry, to_entry)| {
                        let entry =
                            sl2::entry(source, from_entry).ok_or_else(|| self.not_this_save())?;
                        let range = sl2::entry_range(target, to_entry)
                            .ok_or_else(|| self.not_this_save())?;
                        let entry = match steam_id_changed {
                            // Nothing in the data changes, so the entry moves
                            // whole, still encrypted, with its own MD5.
                            None => entry.to_vec(),
                            // The entry is encrypted again with its own IV,
                            // so only the ID changes.
                            Some((old, new)) => {
                                let (mut data, iv) = sl2::decrypt(entry, &encrypted.key)
                                    .zip(sl2::iv(entry))
                                    .with_context(|| {
                                        format!(
                                            "slot {} of the source save doesn't decrypt (the save is damaged)",
                                            from + 1
                                        )
                                    })?;
                                occurrences +=
                                    replace_all(&mut data, &old.to_le_bytes(), &new.to_le_bytes());
                                sl2::seal(&data, &encrypted.key, &iv)
                            }
                        };
                        ensure!(
                            entry.len() == range.len(),
                            "slot {} of the source save isn't the size of your save's slots",
                            from + 1
                        );
                        Ok((range, entry))
                    })
                    .collect::<anyhow::Result<_>>()?;
                Ok((writes, occurrences))
            }
        }
    }

    /// What puts `menu`, `target`'s menu block's data changed, back into
    /// `target` with a new MD5.
    fn menu_write(&self, target: &[u8], menu: &[u8]) -> anyhow::Result<Write> {
        match &self.container {
            Container::Plain(plain) => Ok((
                plain.menu_md5().start..plain.menu_data().end,
                [&md5(menu)[..], menu].concat(),
            )),
            Container::Encrypted(encrypted) => {
                let range =
                    sl2::entry_range(target, encrypted.menu).ok_or_else(|| self.not_this_save())?;
                let iv = sl2::iv(&target[range.clone()]).ok_or_else(|| self.not_this_save())?;
                let entry = sl2::seal(menu, &encrypted.key, &iv);
                // The data keeps its length, so the entry keeps its size.
                ensure!(entry.len() == range.len(), "the menu block changed size");
                Ok((range, entry))
            }
        }
    }
}

/// The name a summary starts with, `None` when blank.
pub(crate) fn name(summary: &[u8]) -> Option<String> {
    let units = summary[..NAME_UNITS * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect::<Vec<_>>();
    String::from_utf16(&units)
        .ok()
        .filter(|name| !name.trim().is_empty())
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

pub(crate) fn md5(bytes: &[u8]) -> [u8; MD5_LEN] {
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

/// Replaces every `old` in `data` with `new`, and says how many there were.
/// It goes left to right and carries on after each replacement: of two
/// `old`s that overlap only the first is replaced, and replaced bytes aren't
/// searched again.
fn replace_all(data: &mut [u8], old: &[u8; 8], new: &[u8; 8]) -> usize {
    let finder = memchr::memmem::Finder::new(old);
    let (mut at, mut count) = (0, 0);
    while let Some(found) = finder.find(&data[at..]) {
        let start = at + found;
        data[start..start + new.len()].copy_from_slice(new);
        count += 1;
        at = start + new.len();
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: [u8; 8] = 76561197960265729u64.to_le_bytes();
    const NEW: [u8; 8] = 76561198012345678u64.to_le_bytes();

    /// [`replace_all`] as it was before it used `memmem` (#130): what it has
    /// to agree with.
    fn replace_all_by_windows(data: &mut [u8], old: &[u8], new: &[u8]) -> usize {
        let (mut at, mut count) = (0, 0);
        while let Some(found) = data[at..]
            .windows(old.len())
            .position(|window| window == old)
        {
            let start = at + found;
            data[start..start + new.len()].copy_from_slice(new);
            count += 1;
            at = start + new.len();
        }
        count
    }

    /// `replace_all` on a copy of `data`, checked against
    /// [`replace_all_by_windows`].
    fn replaced(data: &[u8], old: [u8; 8], new: [u8; 8]) -> (Vec<u8>, usize) {
        let mut ours = data.to_vec();
        let count = replace_all(&mut ours, &old, &new);
        let mut reference = data.to_vec();
        let reference_count = replace_all_by_windows(&mut reference, &old, &new);
        assert_eq!((&ours, count), (&reference, reference_count));
        (ours, count)
    }

    /// xorshift64: the same noise on every run.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next_u64() % n as u64) as usize
        }
    }

    #[test]
    fn replaces_every_id_including_at_the_ends() {
        let data = [&OLD[..], &[7; 5], &OLD, &OLD, &[7; 3], &OLD].concat();
        assert_eq!(
            replaced(&data, OLD, NEW),
            ([&NEW[..], &[7; 5], &NEW, &NEW, &[7; 3], &NEW].concat(), 4)
        );
        assert_eq!(replaced(&OLD, OLD, NEW), (NEW.to_vec(), 1));
    }

    #[test]
    fn no_id_changes_nothing() {
        let mut near = OLD;
        near[7] ^= 1;
        for data in [&[][..], &OLD[..7], &OLD[1..], &near, &[0; 64]] {
            assert_eq!(replaced(data, OLD, NEW), (data.to_vec(), 0), "{data:?}");
        }
    }

    #[test]
    fn overlapping_ids_are_replaced_left_to_right_once() {
        // Twenty 0s hold two whole 8-byte runs of 0s, then four 0s too few
        // for a third.
        assert_eq!(
            replaced(&[0; 20], [0; 8], [9; 8]),
            ([&[9; 16][..], &[0; 4]].concat(), 2)
        );
        let pairs = [1, 2, 1, 2, 1, 2, 1, 2];
        assert_eq!(
            replaced(&[1, 2, 1, 2, 1, 2, 1, 2, 1, 2], pairs, [9; 8]),
            ([9, 9, 9, 9, 9, 9, 9, 9, 1, 2].to_vec(), 1)
        );
        // The replacement and the bytes after it would make another, but
        // the search goes on after it.
        assert_eq!(
            replaced(&[1; 15], [1; 8], [2, 1, 1, 1, 1, 1, 1, 1]),
            ([&[2][..], &[1; 14]].concat(), 1)
        );
    }

    #[test]
    fn replaces_what_the_windows_loop_replaced() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut found = 0;
        for case in 0..5_000 {
            // Two to four distinct bytes, so IDs and overlapping IDs come up
            // often.
            let alphabet = 2 + case % 3;
            let len = rng.below(200);
            let data: Vec<_> = (0..len).map(|_| rng.below(alphabet) as u8).collect();
            let old = match rng.below(3) {
                // One that's there, when the data is long enough.
                0 if len >= 8 => {
                    let at = rng.below(len - 7);
                    data[at..at + 8].try_into().unwrap()
                }
                // A periodic one, which overlaps itself.
                1 => {
                    let period = 1 + rng.below(3);
                    std::array::from_fn(|i| (i % period) as u8)
                }
                _ => std::array::from_fn(|_| rng.below(alphabet) as u8),
            };
            let new = std::array::from_fn(|_| rng.below(alphabet) as u8);
            found += replaced(&data, old, new).1;
        }
        assert!(found > 1_000, "{found}");

        // A slot's worth of noise with the ID planted at both ends, back to
        // back, and here and there.
        let mut slot = vec![0u8; 0x28_0000];
        for chunk in slot.chunks_mut(8) {
            chunk.copy_from_slice(&rng.next_u64().to_le_bytes()[..chunk.len()]);
        }
        let last = slot.len() - 8;
        for at in [0, 8, 16, 0x1_0000, 0x1_0007, 0x1B_F99F, last - 8, last] {
            slot[at..at + 8].copy_from_slice(&OLD);
        }
        // The ID starts and ends with 01, so the one at 0x1_0007 overlaps
        // the one before it by that byte: only the first is replaced.
        let (_, count) = replaced(&slot, OLD, NEW);
        assert_eq!(count, 7);
    }
}
