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
    io::{Read, Write},
    path::{Component, Path},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Validated relative path, `/`-separated.
    pub path: String,
    pub size: u64,
}

/// Writes `entries` to a new archive at `path` (via a temporary file, so a
/// crash never leaves a half-written `payload.zip`).
pub fn write(path: &Utf8Path, entries: &[(String, Vec<u8>)]) -> anyhow::Result<()> {
    let partial = path.with_extension("zip.partial");
    let file = fs::File::create(&partial).with_context(|| format!("failed to create {partial}"))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, contents) in entries {
        validate_entry_path(name)?;
        zip.start_file(name.as_str(), options)?;
        zip.write_all(contents)?;
    }
    zip.finish()?.sync_all()?;
    fs::rename(&partial, path).with_context(|| format!("failed to move {partial} into place"))?;
    Ok(())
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
