//! Saves laid out as Elden Ring's and Sekiro's are, as far as moving
//! characters needs them. The file is a BND4 container whose entries are
//! each a 16-byte MD5 of their data followed by the data, unencrypted:
//!
//! - 10 character slots from `0x300`, all the same size.
//! - The menu block right after them. Its data holds the account's
//!   SteamID64, and the in-use flags and load-menu summaries of the slots
//!   (see [`summary::Layout`]).
//! - More entries after that, left alone.
//!
//! The game rejects a file whose MD5s don't match. A slot's data also
//! records the owner's SteamID64, at a place that depends on the character;
//! a character moved to another account's save gets the new ID, or the game
//! won't load it.

use crate::detect::summary::{self, InUse, SLOT_COUNT};
use anyhow::{Context as _, bail, ensure};
use md5::{Digest, Md5};
use std::ops::Range;

const SLOTS_START: usize = 0x300;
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
    /// The size of each slot's data, after its MD5.
    pub slot_len: usize,
    /// The size of the menu block's data, after its MD5.
    pub menu_len: usize,
    /// In the menu block's data: the account's SteamID64.
    pub steam_id: usize,
    /// In the menu block's data: the in-use flags and the summaries.
    pub summaries: summary::Layout,
    /// Whether a summary starts with the character's name.
    pub names: bool,
    /// In a summary: the character's level, a u32, when the load menu
    /// shows one.
    pub level: Option<usize>,
    /// The name of the place a summary says the character is, if known.
    pub place: fn(&[u8]) -> Option<&'static str>,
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
    pub steam_id64: u64,
    pub slots: Vec<Slot>,
    /// The menu block's data matches its MD5.
    pub menu_checksum_ok: bool,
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

impl SaveLayout {
    /// Slot `index`'s MD5, in the file.
    pub const fn slot_md5(&self, index: usize) -> Range<usize> {
        let start = SLOTS_START + index * (MD5_LEN + self.slot_len);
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

    /// Slot `index`'s summary, in the file.
    pub const fn summary(&self, index: usize) -> Range<usize> {
        let start = self.menu_data().start + self.summaries.first + index * self.summaries.len;
        start..start + self.summaries.len
    }

    /// The account's SteamID64, in the file.
    pub const fn steam_id_range(&self) -> Range<usize> {
        let start = self.menu_data().start + self.steam_id;
        start..start + 8
    }

    /// The smallest file that holds the slots and the menu block.
    pub const fn min_len(&self) -> usize {
        self.menu_data().end
    }

    pub fn check(&self, bytes: &[u8]) -> anyhow::Result<()> {
        ensure!(
            bytes.starts_with(b"BND4"),
            "not {} (no BND4 header)",
            self.what
        );
        ensure!(
            bytes.len() >= self.min_len(),
            "not {} ({} bytes, expected at least {})",
            self.what,
            bytes.len(),
            self.min_len()
        );
        Ok(())
    }

    /// The menu block's data, when `bytes` is a save of this layout whose
    /// menu block matches its MD5.
    pub fn checked_menu<'a>(&self, bytes: &'a [u8]) -> Option<&'a [u8]> {
        self.check(bytes).ok()?;
        self.menu_checksum_ok(bytes)
            .then(|| &bytes[self.menu_data()])
    }

    fn menu_checksum_ok(&self, bytes: &[u8]) -> bool {
        md5(&bytes[self.menu_data()]) == bytes[self.menu_md5()]
    }

    /// Whether slot `index`'s data in `bytes` matches its MD5.
    pub fn slot_checksum_ok(&self, bytes: &[u8], index: usize) -> bool {
        md5(&bytes[self.slot_data(index)]) == bytes[self.slot_md5(index)]
    }

    pub fn steam_id64(&self, bytes: &[u8]) -> anyhow::Result<u64> {
        self.check(bytes)?;
        Ok(u64::from_le_bytes(
            bytes[self.steam_id_range()].try_into().expect("8 bytes"),
        ))
    }

    /// Reads the account and the 10 slots. A save whose menu block fails its
    /// MD5 is refused: its summaries can't be trusted, and the game rejects
    /// it.
    pub fn read(&self, bytes: &[u8]) -> anyhow::Result<SaveInfo> {
        let mut info = self.read_unhashed(bytes)?;
        ensure!(
            info.menu_checksum_ok,
            "its menu block fails its checksum: the save is damaged, or isn't {}",
            self.what
        );
        for slot in &mut info.slots {
            slot.checksum_ok = self.slot_checksum_ok(bytes, slot.index);
        }
        Ok(info)
    }

    /// [`Self::read`] without hashing the slots' data, so every
    /// `checksum_ok` is false: see [`Self::slot_checksum_ok`].
    fn read_unhashed(&self, bytes: &[u8]) -> anyhow::Result<SaveInfo> {
        let steam_id64 = self.steam_id64(bytes)?;
        let menu = self
            .summaries
            .read(&bytes[self.menu_data()])
            .context("the menu block is too small for its summaries")?;
        let slots = menu
            .slots
            .iter()
            .enumerate()
            .map(|(index, summary)| {
                let bytes = &bytes[self.summary(index)];
                let active = summary.play_time.in_use;
                Slot {
                    index,
                    active,
                    name: self.names.then(|| name(bytes)).flatten(),
                    level: self.level.map(|at| u32_at(bytes, at)),
                    seconds_played: summary.play_time.seconds_played,
                    place: active.then(|| (self.place)(bytes)).flatten(),
                    checksum_ok: false,
                }
            })
            .collect();
        Ok(SaveInfo {
            steam_id64,
            slots,
            menu_checksum_ok: self.menu_checksum_ok(bytes),
        })
    }

    /// Copies the character in `source`'s slot `from` into `target`'s slot
    /// `to`: the slot's data, its summary and its in-use flag. The SteamID64
    /// inside the copied data becomes `target`'s, and the checksums are
    /// recomputed. `source` and `target` may be the same save (read before
    /// writing). Nothing is written on an error.
    pub fn copy_character(
        &self,
        source: &[u8],
        from: usize,
        target: &mut [u8],
        to: usize,
    ) -> anyhow::Result<CopyReport> {
        check_index(from)?;
        check_index(to)?;
        let source_info = self.read_unhashed(source)?;
        let target_info = self.read_unhashed(target)?;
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
        // The summary comes from one menu block, and the other is written
        // back with a new MD5: neither may be damaged.
        if !source_info.menu_checksum_ok {
            bail!("the source save's menu block fails its checksum (the save is damaged)");
        }
        if !target_info.menu_checksum_ok {
            bail!("your save's menu block fails its checksum (the save is damaged)");
        }
        let replaced = target_info.slots[to]
            .active
            .then(|| target_info.slots[to].who());

        let mut data = source[self.slot_data(from)].to_vec();
        let (old_id, new_id) = (source_info.steam_id64, target_info.steam_id64);
        let steam_id_changed =
            (old_id != new_id && old_id != 0 && new_id != 0).then_some((old_id, new_id));
        let steam_id_occurrences = match steam_id_changed {
            Some((old, new)) => replace_all(&mut data, &old.to_le_bytes(), &new.to_le_bytes()),
            None => 0,
        };
        if steam_id_changed.is_some() && steam_id_occurrences == 0 {
            bail!(
                "couldn't find the source account's ID in the character's data, so it can't be moved to another account safely"
            );
        }

        target[self.slot_data(to)].copy_from_slice(&data);
        target[self.slot_md5(to)].copy_from_slice(&md5(&data));
        target[self.summary(to)].copy_from_slice(&source[self.summary(from)]);
        // Where a slot with a place is in use, the summary brings that along.
        if let InUse::Flags(flags) = self.summaries.in_use {
            target[self.menu_data().start + flags + to] = 1;
        }
        let digest = md5(&target[self.menu_data()]);
        target[self.menu_md5()].copy_from_slice(&digest);

        Ok(CopyReport {
            replaced,
            name: slot.name.clone(),
            steam_id_changed,
            steam_id_occurrences,
        })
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

/// Replaces every `old` in `data` with `new` (the same length), and says
/// how many there were.
fn replace_all(data: &mut [u8], old: &[u8], new: &[u8]) -> usize {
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
