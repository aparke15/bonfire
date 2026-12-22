//! Snapshot payload archives (`payload.zip`) and checksums.
//!
//! Every entry name read from an archive is validated: relative, `/`-separated,
//! no `..`, no backslashes, regular files only. Anything else fails the whole
//! read, so a crafted archive can never write outside the restore target.

use anyhow::{Context as _, bail};
use camino::Utf8Path;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Component, Path},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

/// The Deflate level for entries worth compressing. On a real Elden Ring
/// save, level 2 takes about 30% less time than the default level 6 for an
/// archive about 2% bigger (level 1 is faster still, but about 15% bigger).
const DEFLATE_LEVEL: i64 = 2;

/// How [`looks_incompressible`] samples an entry: this many windows of
/// [`PROBE_WINDOW_LEN`] bytes, spread evenly from its start to its end.
const PROBE_WINDOWS: usize = 64;
const PROBE_WINDOW_LEN: usize = 4 * 1024;

/// Bits per byte above which an entry is stored rather than deflated. At
/// this entropy, Huffman coding saves at most (8 − 7.9) / 8 = 1.25%.
/// Encrypted saves (the Dark Souls games, Nightreign) sample at about 7.998;
/// Elden Ring, Sekiro and Lies of P saves sample at 5 or less.
const STORE_ABOVE_ENTROPY: f64 = 7.9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Validated relative path, `/`-separated.
    pub path: String,
    pub size: u64,
}

/// Writes `entries` to a new archive at `path` (via a temporary file, so a
/// crash never leaves a half-written `payload.zip`) and returns the
/// archive's checksum, as [`sha256_file`] would compute it.
///
/// The archive is built in memory, hashed, then written, synced and moved
/// into place, so the checksum is of exactly the bytes written. Entries that
/// look encrypted are stored, since Deflate can't shrink them; the rest are
/// deflated.
pub fn write(path: &Utf8Path, entries: &[(String, Vec<u8>)]) -> anyhow::Result<String> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, contents) in entries {
        validate_entry_path(name)?;
        zip.start_file(name.as_str(), entry_options(contents))?;
        zip.write_all(contents)?;
    }
    let bytes = zip.finish()?.into_inner();
    let checksum = sha256_bytes(&bytes);

    let partial = path.with_extension("zip.partial");
    {
        let mut file =
            fs::File::create(&partial).with_context(|| format!("failed to create {partial}"))?;
        file.write_all(&bytes)
            .with_context(|| format!("failed to write {partial}"))?;
        file.sync_all()?;
    }
    fs::rename(&partial, path).with_context(|| format!("failed to move {partial} into place"))?;
    Ok(checksum)
}

fn entry_options(contents: &[u8]) -> SimpleFileOptions {
    let options = SimpleFileOptions::default();
    if looks_incompressible(contents) {
        options.compression_method(CompressionMethod::Stored)
    } else {
        options
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(DEFLATE_LEVEL))
    }
}

/// Whether `contents` looks like ciphertext (or other data Deflate can't
/// shrink), judged from the byte entropy of samples spread across it.
/// Either answer gives a valid archive; a wrong one only costs time or
/// space.
fn looks_incompressible(contents: &[u8]) -> bool {
    let mut counts = [0u64; 256];
    let mut count = |window: &[u8]| {
        for &byte in window {
            counts[usize::from(byte)] += 1;
        }
    };
    if contents.len() <= PROBE_WINDOWS * PROBE_WINDOW_LEN {
        count(contents);
    } else {
        let stride = (contents.len() - PROBE_WINDOW_LEN) / (PROBE_WINDOWS - 1);
        for index in 0..PROBE_WINDOWS {
            count(&contents[index * stride..][..PROBE_WINDOW_LEN]);
        }
    }
    let total = counts.iter().sum::<u64>() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|&&n| n > 0)
        .map(|&n| {
            let p = n as f64 / total;
            -p * p.log2()
        })
        .sum();
    entropy > STORE_ABOVE_ENTROPY
}

pub fn inventory(path: &Utf8Path) -> anyhow::Result<Vec<ArchiveEntry>> {
    let mut archive = open(path)?;
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.into_owned();
        validate_entry(&name, entry.unix_mode(), entry.is_symlink())?;
        entries.push(ArchiveEntry {
            path: name,
            size: entry.size(),
        });
    }
    Ok(entries)
}

/// Reads the named entries into memory. Fails if any is missing.
pub fn read_entries(path: &Utf8Path, names: &[&str]) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let mut archive = open(path)?;
    names
        .iter()
        .map(|name| {
            validate_entry_path(name)?;
            let mut entry = archive
                .by_name(name)
                .with_context(|| format!("{name} is missing from {path}"))?;
            let mut contents = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut contents)?;
            Ok((name.to_string(), contents))
        })
        .collect()
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

pub fn sha256_file(path: &Utf8Path) -> anyhow::Result<String> {
    let mut file = fs::File::open(path).with_context(|| format!("failed to open {path}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

fn open(path: &Utf8Path) -> anyhow::Result<ZipArchive<fs::File>> {
    let file = fs::File::open(path).with_context(|| format!("failed to open {path}"))?;
    ZipArchive::new(file).with_context(|| format!("{path} is not a readable zip archive"))
}

fn validate_entry(name: &str, unix_mode: Option<u32>, is_symlink: bool) -> anyhow::Result<()> {
    let file_type = unix_mode.map(|mode| mode & 0o170000).unwrap_or(0);
    if is_symlink || (file_type != 0 && file_type != 0o100000) {
        bail!("unsupported zip entry type: {name}");
    }
    validate_entry_path(name)
}

pub(crate) fn validate_entry_path(name: &str) -> anyhow::Result<()> {
    if name.is_empty() || name.contains('\\') || name.contains(':') {
        bail!("unsafe zip entry path: {name}");
    }
    let path = Path::new(name);
    if path.is_absolute()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        bail!("unsafe zip entry path: {name}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_entries() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        write(
            &path,
            &[
                ("a.sl2".into(), b"one".to_vec()),
                ("sub/b.sl2".into(), b"two".to_vec()),
            ],
        )
        .unwrap();

        let inventory = inventory(&path).unwrap();
        assert_eq!(
            inventory,
            vec![
                ArchiveEntry {
                    path: "a.sl2".into(),
                    size: 3
                },
                ArchiveEntry {
                    path: "sub/b.sl2".into(),
                    size: 3
                },
            ]
        );
        let entries = read_entries(&path, &["sub/b.sl2"]).unwrap();
        assert_eq!(entries, vec![("sub/b.sl2".to_string(), b"two".to_vec())]);
        assert!(!dir.join("payload.zip.partial").exists());
    }

    /// Bytes Deflate can't shrink, like an encrypted Dark Souls save.
    fn ciphertext_like(len: usize) -> Vec<u8> {
        (0u64..)
            .flat_map(|block| Sha256::digest(block.to_le_bytes()).to_vec())
            .take(len)
            .collect()
    }

    /// Mostly zeros with short records, like an Elden Ring save.
    fn save_like(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| if i % 64 < 8 { (i / 64) as u8 } else { 0 })
            .collect()
    }

    #[test]
    fn returns_the_checksum_of_the_archive_it_wrote() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        let checksum = write(
            &path,
            &[
                ("DS30000.sl2".into(), ciphertext_like(1 << 20)),
                ("ER0000.sl2".into(), save_like(1 << 20)),
            ],
        )
        .unwrap();

        assert_eq!(checksum, sha256_file(&path).unwrap());
        assert_eq!(checksum, sha256_bytes(&fs::read(&path).unwrap()));
    }

    #[test]
    fn stores_entries_that_look_encrypted_and_deflates_the_rest() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        let entries = vec![
            ("DS30000.sl2".to_string(), ciphertext_like(1 << 20)),
            ("ER0000.sl2".to_string(), save_like(1 << 20)),
            ("small.sl2".to_string(), ciphertext_like(100)),
            ("empty.sl2".to_string(), Vec::new()),
        ];
        write(&path, &entries).unwrap();

        let mut archive = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        let methods: Vec<_> = (0..archive.len())
            .map(|index| {
                let entry = archive.by_index(index).unwrap();
                (entry.name().unwrap().into_owned(), entry.compression())
            })
            .collect();
        assert_eq!(
            methods,
            vec![
                ("DS30000.sl2".to_string(), CompressionMethod::Stored),
                ("ER0000.sl2".to_string(), CompressionMethod::Deflated),
                ("small.sl2".to_string(), CompressionMethod::Deflated),
                ("empty.sl2".to_string(), CompressionMethod::Deflated),
            ]
        );
        assert!(archive.by_name("ER0000.sl2").unwrap().compressed_size() < 1 << 16);

        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(read_entries(&path, &names).unwrap(), entries);
    }

    #[test]
    fn reads_archives_deflated_at_the_old_default_level() {
        // Up to 0.1.0-beta.4, every entry was deflated at level 6.
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        let entries = vec![
            ("DS30000.sl2".to_string(), ciphertext_like(1 << 20)),
            ("ER0000.sl2".to_string(), save_like(1 << 20)),
        ];
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, contents) in &entries {
            zip.start_file(
                name.as_str(),
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap();

        assert_eq!(
            inventory(&path).unwrap(),
            vec![
                ArchiveEntry {
                    path: "DS30000.sl2".into(),
                    size: 1 << 20
                },
                ArchiveEntry {
                    path: "ER0000.sl2".into(),
                    size: 1 << 20
                },
            ]
        );
        assert_eq!(
            read_entries(&path, &["DS30000.sl2", "ER0000.sl2"]).unwrap(),
            entries
        );
    }

    #[test]
    fn only_entries_that_look_encrypted_are_incompressible() {
        assert!(looks_incompressible(&ciphertext_like(1 << 20)));
        // Sampled whole rather than in windows.
        assert!(looks_incompressible(&ciphertext_like(64 * 1024)));

        assert!(!looks_incompressible(&save_like(1 << 20)));
        assert!(!looks_incompressible(&vec![0; 1 << 20]));
        // Too short to tell; deflating it costs nothing.
        assert!(!looks_incompressible(&ciphertext_like(100)));
        assert!(!looks_incompressible(&[]));
        // Partly encrypted, partly not: still worth deflating.
        let mut mixed = ciphertext_like(1 << 20);
        mixed.extend(save_like(1 << 20));
        assert!(!looks_incompressible(&mixed));

        // Lengths just past whole-entry sampling, or not a multiple of the
        // window count, sample in bounds.
        let sampled_whole = PROBE_WINDOWS * PROBE_WINDOW_LEN;
        for len in [
            sampled_whole + 1,
            sampled_whole + PROBE_WINDOWS - 1,
            3_000_017,
        ] {
            assert!(looks_incompressible(&ciphertext_like(len)), "{len}");
        }
    }

    #[test]
    fn write_rejects_unsafe_names_before_creating_anything() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        let err = write(
            &path,
            &[
                ("ok.sl2".into(), b"one".to_vec()),
                ("../escape.sl2".into(), b"two".to_vec()),
            ],
        )
        .unwrap_err();

        assert!(err.to_string().contains("unsafe zip entry path"));
        assert!(!path.exists());
        assert!(!dir.join("payload.zip.partial").exists());
    }

    #[test]
    fn rejects_unsafe_names() {
        for name in [
            "../escape.sl2",
            "/abs.sl2",
            "a\\b.sl2",
            "C:evil.sl2",
            "./a.sl2",
            "a/../b.sl2",
            "",
        ] {
            assert!(
                validate_entry_path(name).is_err(),
                "{name} should be rejected"
            );
        }
        assert!(validate_entry_path("dir/ok.sl2").is_ok());
    }

    #[test]
    fn inventory_rejects_traversal_written_by_another_tool() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("payload.zip");
        crate::test_support::write_raw_zip(&path, &[("../escape.sl2", b"x")]);

        let err = inventory(&path).unwrap_err();
        assert!(err.to_string().contains("unsafe zip entry path"));
    }
}
