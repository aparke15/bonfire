//! The `.sl2` container the Dark Souls games share: a BND4 of
//! `USER_DATA0NN` entries, each encrypted with the game's save key.
//!
//! - The BND4 header has the entry count at `+0x0C` and each entry header's
//!   size at `+0x20`. Entry headers follow from `+0x40`, each with the
//!   entry's size (a u64) at `+0x08` and its offset (a u32) at `+0x10`.
//! - An entry is an MD5 of the rest, a 16-byte IV, then AES-128-CBC
//!   ciphertext. Its data starts with its own length, a u32, and is padded
//!   to whole blocks: up to 15 bytes, each holding the padding's length,
//!   or none when the data fills its last block. (DS1R, DS2 and DS3 all
//!   pad this way; it's PKCS#7 without the extra block.)
//!
//! Elden Ring and Sekiro use the same container without the encryption, at
//! fixed offsets, and are read without this module.

use aes::Aes128;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::NoPadding};
use md5::{Digest, Md5};
use std::ops::Range;

const MD5_LEN: usize = 0x10;
const IV_LEN: usize = 0x10;
const BLOCK_LEN: usize = 0x10;

/// Entry `index` of the BND4 container `bytes`, or `None` when `bytes`
/// isn't one or doesn't hold the entry.
pub(crate) fn entry(bytes: &[u8], index: usize) -> Option<&[u8]> {
    bytes.get(entry_range(bytes, index)?)
}

/// Where entry `index` is in `bytes` (see [`entry`]).
pub(crate) fn entry_range(bytes: &[u8], index: usize) -> Option<Range<usize>> {
    if !bytes.starts_with(b"BND4") {
        return None;
    }
    let count = usize::try_from(u32::from_le_bytes(read(bytes, 0x0C)?)).ok()?;
    if index >= count {
        return None;
    }
    let header_len = usize::try_from(u64::from_le_bytes(read(bytes, 0x20)?)).ok()?;
    let header = header_len.checked_mul(index)?.checked_add(0x40)?;
    let len = usize::try_from(u64::from_le_bytes(read(bytes, header.checked_add(0x08)?)?)).ok()?;
    let offset =
        usize::try_from(u32::from_le_bytes(read(bytes, header.checked_add(0x10)?)?)).ok()?;
    let range = offset..offset.checked_add(len)?;
    bytes.get(range.clone()).map(|_| range)
}

/// Whether `entry` matches its MD5.
pub(crate) fn md5_ok(entry: &[u8]) -> bool {
    entry
        .split_at_checked(MD5_LEN)
        .is_some_and(|(md5, rest)| Md5::digest(rest).as_slice() == md5)
}

/// The IV of `entry`, a whole one (see [`decrypt`]).
pub(crate) fn iv(entry: &[u8]) -> Option<[u8; IV_LEN]> {
    read(entry, MD5_LEN)
}

/// The data of `entry`, decrypted with `key`, from its length field on
/// (the games' offsets count it) and without the padding. `None` when the
/// entry doesn't match its MD5, or doesn't decrypt to data of its own
/// length followed by the games' padding, which is how a wrong key shows.
pub(crate) fn decrypt(entry: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    if !md5_ok(entry) {
        return None;
    }
    let (iv, ciphertext) = entry[MD5_LEN..].split_first_chunk::<IV_LEN>()?;
    let mut data = ciphertext.to_vec();
    cbc::Decryptor::<Aes128>::new(key.into(), iv.into())
        .decrypt_padded::<NoPadding>(&mut data)
        .ok()?;
    let len = usize::try_from(u32::from_le_bytes(read(&data, 0)?)).ok()?;
    let end = len.checked_add(4)?;
    let padding = data.get(end..)?;
    if padding.len() >= BLOCK_LEN
        || padding
            .iter()
            .any(|&byte| usize::from(byte) != padding.len())
    {
        return None;
    }
    data.truncate(end);
    Some(data)
}

/// `data` (starting with its length field, as [`decrypt`] gives it)
/// encrypted with `key` and `iv` as an entry: an MD5, the IV, then the
/// ciphertext, padded as the games pad. Sealing what an entry decrypts to,
/// with its own IV, gives the entry back.
pub(crate) fn seal(data: &[u8], key: &[u8; 16], iv: &[u8; IV_LEN]) -> Vec<u8> {
    let padding = (BLOCK_LEN - data.len() % BLOCK_LEN) % BLOCK_LEN;
    let mut buffer = data.to_vec();
    buffer.resize(data.len() + padding, padding as u8);
    let len = buffer.len();
    let ciphertext = cbc::Encryptor::<Aes128>::new(key.into(), iv.into())
        .encrypt_padded::<NoPadding>(&mut buffer, len)
        .expect("whole blocks");
    let rest = [&iv[..], ciphertext].concat();
    [Md5::digest(&rest).as_slice(), &rest].concat()
}

fn read<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// A character in a Dark Souls game's fake save: its slot, play
    /// time and place, and the name and level the load menu shows.
    pub struct Character {
        pub slot: usize,
        pub seconds_played: u32,
        pub place_id: u32,
        pub name: &'static str,
        pub level: u32,
    }

    impl Character {
        /// The name, as a summary holds it.
        pub fn utf16_name(&self) -> Vec<u8> {
            self.name
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect()
        }
    }

    pub fn character(
        slot: usize,
        name: &'static str,
        level: u32,
        seconds_played: u32,
        place_id: u32,
    ) -> Character {
        Character {
            slot,
            seconds_played,
            place_id,
            name,
            level,
        }
    }

    /// Unnamed characters: the slot, play time and place ID of each.
    pub fn characters(characters: &[(usize, u32, u32)]) -> Vec<Character> {
        characters
            .iter()
            .map(|&(slot, seconds, place_id)| character(slot, "", 0, seconds, place_id))
            .collect()
    }

    /// [`seal`] with a fixed IV.
    pub fn encrypt(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
        seal(data, key, &[0x5A; IV_LEN])
    }

    /// `save` with entry `index`'s data edited by `edit`, and encrypted
    /// again with `key` and the entry's own IV.
    pub fn edit_entry(
        save: &[u8],
        index: usize,
        key: &[u8; 16],
        edit: impl FnOnce(&mut Vec<u8>),
    ) -> Vec<u8> {
        let old = entry(save, index);
        let mut data = decrypt(old, key).unwrap();
        edit(&mut data);
        with_entry(save, index, &seal(&data, key, &iv(old).unwrap()))
    }

    /// `save` with `new` as its entry `index`.
    pub fn with_entry(save: &[u8], index: usize, new: &[u8]) -> Vec<u8> {
        let count = u32::from_le_bytes(read(save, 0x0C).unwrap()) as usize;
        let mut entries: Vec<_> = (0..count).map(|index| entry(save, index)).collect();
        entries[index] = new;
        container(&entries)
    }

    pub fn entry(save: &[u8], index: usize) -> &[u8] {
        super::entry(save, index).unwrap()
    }

    /// `save` with a byte of entry `index` flipped, so it fails its MD5.
    pub fn damage(save: &[u8], index: usize) -> Vec<u8> {
        let mut save = save.to_vec();
        let at = entry_range(&save, index).unwrap().start + 0x30;
        save[at] ^= 1;
        save
    }

    /// The entries of `after` that differ from `before`'s. Nothing else may
    /// differ: not the size, the headers, or anything between entries.
    pub fn changed_entries(before: &[u8], after: &[u8]) -> Vec<usize> {
        assert_eq!(before.len(), after.len(), "the size changed");
        let count = u32::from_le_bytes(read(before, 0x0C).unwrap()) as usize;
        let ranges: Vec<_> = (0..count)
            .map(|index| entry_range(before, index).unwrap())
            .collect();
        for (at, (was, is)) in before.iter().zip(after).enumerate() {
            assert!(
                was == is || ranges.iter().any(|range| range.contains(&at)),
                "{at:#x}, outside the entries, changed"
            );
        }
        (0..count)
            .filter(|&index| before[ranges[index].clone()] != after[ranges[index].clone()])
            .collect()
    }

    /// A container of entries holding `data`, encrypted with `key`, each
    /// with its own IV.
    pub fn sealed<'a>(data: impl IntoIterator<Item = &'a Vec<u8>>, key: &[u8; 16]) -> Vec<u8> {
        let entries: Vec<_> = data
            .into_iter()
            .enumerate()
            .map(|(index, data)| seal(data, key, &[index as u8 + 1; IV_LEN]))
            .collect();
        container(&entries.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }

    /// A BND4 container of `entries`, with the games' 0x20-byte entry
    /// headers.
    pub fn container(entries: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x40 + entries.len() * 0x20];
        bytes[..4].copy_from_slice(b"BND4");
        bytes[0x0C..0x10].copy_from_slice(&u32::try_from(entries.len()).unwrap().to_le_bytes());
        bytes[0x20..0x28].copy_from_slice(&0x20u64.to_le_bytes());
        for (index, entry) in entries.iter().enumerate() {
            let header = 0x40 + index * 0x20;
            let offset = u32::try_from(bytes.len()).unwrap();
            bytes[header + 0x08..header + 0x10]
                .copy_from_slice(&(entry.len() as u64).to_le_bytes());
            bytes[header + 0x10..header + 0x14].copy_from_slice(&offset.to_le_bytes());
            bytes.extend_from_slice(entry);
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 16] = *b"0123456789abcdef";

    /// Data of `len` bytes after its length field.
    fn data(len: u32) -> Vec<u8> {
        let mut data = len.to_le_bytes().to_vec();
        data.extend((0..len).map(|i| i as u8));
        data
    }

    #[test]
    fn entries_are_found_through_their_headers() {
        let bytes = fake::container(&[b"first", b"", b"third"]);
        assert_eq!(entry(&bytes, 0), Some(&b"first"[..]));
        assert_eq!(entry(&bytes, 1), Some(&b""[..]));
        assert_eq!(entry(&bytes, 2), Some(&b"third"[..]));
        assert_eq!(entry(&bytes, 3), None);
        // Past the entry count, even where a header would be.
        let mut fewer = bytes.clone();
        fewer[0x0C] = 2;
        assert_eq!(entry(&fewer, 2), None);
        assert_eq!(entry(&bytes[..bytes.len() - 1], 2), None);
        assert_eq!(entry(b"BND3", 0), None);
        let mut huge = bytes.clone();
        huge[0x20..0x28].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(entry(&huge, 2), None);
    }

    #[test]
    fn sealing_what_an_entry_decrypts_to_gives_the_entry_back() {
        // With and without padding, as DS2's slots (0x1B2C0 bytes) have none.
        for len in [0, 11, 12, 28, 0x1_B2BC, 0x6_0000] {
            let entry = seal(&data(len), &KEY, &[7; IV_LEN]);
            assert!(md5_ok(&entry));
            let iv = iv(&entry).unwrap();
            assert_eq!(iv, [7; IV_LEN]);
            let decrypted = decrypt(&entry, &KEY).unwrap();
            assert_eq!(decrypted, data(len));
            assert_eq!(seal(&decrypted, &KEY, &iv), entry);
        }
        let mut damaged = seal(&data(40), &KEY, &[7; IV_LEN]);
        damaged[0x30] ^= 1;
        assert!(!md5_ok(&damaged));
        assert!(!md5_ok(&[0; 8]));
    }

    #[test]
    fn damaged_entries_and_wrong_keys_give_nothing() {
        let entry = fake::encrypt(&data(100), &KEY);
        assert_eq!(decrypt(&entry, b"fedcba9876543210"), None);
        // Damaged in the middle, where the length and padding still look
        // right and only the MD5 shows it.
        let mut damaged = entry.clone();
        damaged[0x10 + 0x10 + 0x30] ^= 1;
        assert_eq!(decrypt(&damaged, &KEY), None);
        // Data claiming more, or less, than there is.
        for len in [101u32, 200, 99, 60] {
            let mut lying = data(100);
            lying[..4].copy_from_slice(&len.to_le_bytes());
            assert_eq!(decrypt(&fake::encrypt(&lying, &KEY), &KEY), None);
        }
        // Or followed by PKCS#7's extra block, which the games never add.
        let padded = [data(12), vec![0x10; 0x10]].concat();
        assert_eq!(decrypt(&fake::encrypt(&padded, &KEY), &KEY), None);
        // Too short, or not whole blocks, with a matching MD5.
        for rest in [&[0u8; 8][..], &[0; 16], &[0; 40]] {
            let short = [Md5::digest(rest).as_slice(), rest].concat();
            assert_eq!(decrypt(&short, &KEY), None);
        }
        assert_eq!(decrypt(&[], &KEY), None);
    }
}
