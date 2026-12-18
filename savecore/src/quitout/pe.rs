//! The parts of a loaded PE image (the game's `.exe`) that instant quitout
//! needs: whether it is 32- or 64-bit, its size and sections, and its file
//! version. Read from the process's memory, where the loader put the headers
//! at the image base.

use crate::memory::ProcessMemory;
use anyhow::{Context as _, bail};

const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;
/// `VS_FIXEDFILEINFO.dwSignature`, little-endian.
const FIXED_FILE_INFO_SIGNATURE: [u8; 4] = [0xBD, 0x04, 0xEF, 0xFE];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Image {
    pub base: u64,
    /// `SizeOfImage`: every section lies within `base..base + size`.
    pub size: u64,
    /// 4 for a 32-bit image, 8 for 64-bit.
    pub pointer_size: u8,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    pub name: String,
    /// Relative to the image base.
    pub rva: u32,
    pub size: u32,
    pub characteristics: u32,
}

impl Section {
    pub fn is_code(&self) -> bool {
        self.characteristics & (IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE) != 0
    }

    pub fn is_writable(&self) -> bool {
        self.characteristics & IMAGE_SCN_MEM_WRITE != 0
    }
}

impl Image {
    /// Whether `address` lies in a writable section, where the game's
    /// global variables live.
    pub fn in_writable_section(&self, address: u64) -> bool {
        self.sections.iter().any(|section| {
            let start = self.base + u64::from(section.rva);
            section.is_writable()
                && address >= start
                && address < start + u64::from(section.size.max(1))
        })
    }
}

/// Reads the headers of the image loaded at `base`.
pub(crate) fn read_image(memory: &dyn ProcessMemory, base: u64) -> anyhow::Result<Image> {
    let mut dos = [0u8; 0x40];
    memory
        .read(base, &mut dos)
        .context("failed to read the game's executable headers")?;
    if &dos[..2] != b"MZ" {
        bail!("the game's executable headers aren't where expected");
    }
    let nt = base + u64::from(u32_at(&dos, 0x3C));
    // Signature, file header and the start of the optional header.
    let mut headers = [0u8; 24 + 64];
    memory
        .read(nt, &mut headers)
        .context("failed to read the game's executable headers")?;
    if &headers[..4] != b"PE\0\0" {
        bail!("the game's executable headers aren't where expected");
    }
    let sections = usize::from(u16_at(&headers, 6));
    let optional_size = u64::from(u16_at(&headers, 20));
    let pointer_size = match u16_at(&headers, 24) {
        0x10B => 4,
        0x20B => 8,
        magic => bail!("unexpected executable format ({magic:#x})"),
    };
    // SizeOfImage sits at the same offset in both optional header formats.
    let size = u64::from(u32_at(&headers, 24 + 56));

    let mut table = vec![0u8; sections * 40];
    memory
        .read(nt + 24 + optional_size, &mut table)
        .context("failed to read the game's section table")?;
    let sections = table
        .as_chunks::<40>()
        .0
        .iter()
        .map(|header| Section {
            name: String::from_utf8_lossy(&header[..8])
                .trim_end_matches('\0')
                .to_string(),
            size: u32_at(header, 8),
            rva: u32_at(header, 12),
            characteristics: u32_at(header, 36),
        })
        .collect();
    Ok(Image {
        base,
        size,
        pointer_size,
        sections,
    })
}

/// The file version (`1.2.0.0`) from a `VS_FIXEDFILEINFO` in `resources`,
/// the bytes of the image's `.rsrc` section.
pub(crate) fn file_version(resources: &[u8]) -> Option<[u16; 4]> {
    let at = memchr::memmem::find(resources, &FIXED_FILE_INFO_SIGNATURE)?;
    let info = resources.get(at..at + 16)?;
    let (ms, ls) = (u32_at(info, 8), u32_at(info, 12));
    Some([(ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16])
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_after_the_signature() {
        let mut resources = vec![0u8; 32];
        resources.extend_from_slice(&FIXED_FILE_INFO_SIGNATURE);
        resources.extend_from_slice(&0x0001_0000u32.to_le_bytes()); // struct version
        resources.extend_from_slice(&0x0001_0006u32.to_le_bytes()); // 1.6
        resources.extend_from_slice(&0x0000_0002u32.to_le_bytes()); // .0.2
        assert_eq!(file_version(&resources), Some([1, 6, 0, 2]));
        assert_eq!(file_version(&[0u8; 64]), None);
        // A signature too close to the end isn't read past it.
        assert_eq!(file_version(&FIXED_FILE_INFO_SIGNATURE), None);
    }

    /// The test executable is a real PE image on Windows.
    #[cfg(windows)]
    #[test]
    fn reads_its_own_image() {
        use crate::memory::{MemoryProvider, PlatformMemoryProvider};
        let memory = PlatformMemoryProvider.open(std::process::id()).unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let module = memory
            .modules()
            .unwrap()
            .into_iter()
            .find(|module| module.name.eq_ignore_ascii_case(name))
            .unwrap();

        let image = read_image(memory.as_ref(), module.base).unwrap();

        assert_eq!(image.pointer_size, 8);
        assert!(image.size > 0);
        let text = image.sections.iter().find(|s| s.name == ".text").unwrap();
        assert!(text.is_code() && !text.is_writable());
        let data = image.sections.iter().find(|s| s.name == ".data").unwrap();
        assert!(data.is_writable() && !data.is_code());
        let static_value = &FIXED_FILE_INFO_SIGNATURE as *const _ as u64;
        // A constant lives in read-only data, not a writable section.
        assert!(!image.in_writable_section(static_value));
    }
}
