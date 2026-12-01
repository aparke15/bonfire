//! On-disk snapshot format.
//!
//! A snapshot is a directory, normally `<backup root>/<game>/<timestamp>/`,
//! holding `payload.zip` (the save files, relative to the save directory) and
//! `metadata.json` ([`SnapshotMetadata`]). The metadata is written last, so a
//! directory without it is an incomplete snapshot. Nothing in the metadata
//! points at absolute paths inside the backup root, so the root can be moved.

use crate::{
    archive,
    types::{SnapshotIntegrity, SnapshotSummary, SnapshotWarning},
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{fs, io};

pub const FORMAT_VERSION: u32 = 1;
pub const METADATA_FILE: &str = "metadata.json";
pub const PAYLOAD_FILE: &str = "payload.zip";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    /// Made on request.
    #[default]
    Manual,
    /// Made by quicksave.
    Quick,
    /// Made automatically when the save changed or the game exited.
    Auto,
    /// Made automatically right before a restore overwrote the save.
    Safety,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFile {
    /// Path relative to the save directory, `/`-separated.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMetadata {
    pub format_version: u32,
    pub game_slug: String,
    pub game_name: String,
    /// RFC 3339, UTC.
    pub created_at: String,
    pub kind: SnapshotKind,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// The folder (see [`crate::folders`]) the snapshot is filed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub steam_id64: Option<String>,
    /// The save directory the files were copied from (informational).
    pub source_path: String,
    pub files: Vec<SnapshotFile>,
    pub archive_sha256: String,
    pub app_version: String,
}

/// A snapshot that is complete enough to restore from.
#[derive(Debug, Clone)]
pub(crate) struct LoadedSnapshot {
    pub summary: SnapshotSummary,
    pub metadata: SnapshotMetadata,
    pub archive_path: Utf8PathBuf,
}

impl LoadedSnapshot {
    pub fn verify_archive(&self) -> anyhow::Result<bool> {
        Ok(archive::sha256_file(&self.archive_path)? == self.metadata.archive_sha256)
    }
}

/// Creates a fresh, uniquely named snapshot directory for `game_slug`.
pub(crate) fn create_snapshot_dir(
    backup_root: &Utf8Path,
    game_slug: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Utf8PathBuf> {
    let game_dir = backup_root.join(game_slug);
    fs::create_dir_all(&game_dir).with_context(|| format!("failed to create {game_dir}"))?;
    let base = now.format("%Y%m%dT%H%M%S%.3fZ").to_string();
    for attempt in 0..100 {
        let name = if attempt == 0 {
            base.clone()
        } else {
            // Zero-padded so names sort in creation order as strings.
            format!("{base}-{attempt:02}")
        };
        let dir = game_dir.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).with_context(|| format!("failed to create {dir}")),
        }
    }
    bail!("could not find a free snapshot directory name under {game_dir}")
}

pub(crate) fn write_metadata(dir: &Utf8Path, metadata: &SnapshotMetadata) -> anyhow::Result<()> {
    let path = dir.join(METADATA_FILE);
    let partial = dir.join(format!("{METADATA_FILE}.partial"));
    fs::write(&partial, serde_json::to_vec_pretty(metadata)?)
        .with_context(|| format!("failed to write {partial}"))?;
    fs::rename(&partial, &path).with_context(|| format!("failed to move {partial} into place"))?;
    Ok(())
}

fn read_metadata(dir: &Utf8Path) -> Result<SnapshotMetadata, SnapshotWarning> {
    let bytes = match fs::read(dir.join(METADATA_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(SnapshotWarning::MissingMetadata);
        }
        Err(_) => return Err(SnapshotWarning::InvalidMetadata),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| SnapshotWarning::InvalidMetadata)?;
    match value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(version) if version == u64::from(FORMAT_VERSION) => {}
        // Prototype snapshots had no version field; treat them like any other
        // unknown format rather than guessing at their layout.
        _ => return Err(SnapshotWarning::UnsupportedFormatVersion),
    }
    serde_json::from_value(value).map_err(|_| SnapshotWarning::InvalidMetadata)
}

/// `<game>/<timestamp>` for snapshots inside the backup root, otherwise the
/// directory path.
fn snapshot_id(backup_root: &Utf8Path, dir: &Utf8Path) -> String {
    match dir.strip_prefix(backup_root) {
        Ok(relative) if relative.components().count() == 2 => relative.as_str().replace('\\', "/"),
        _ => dir.to_string(),
    }
}

/// Summarizes a snapshot directory without hashing anything.
pub(crate) fn summarize(
    backup_root: &Utf8Path,
    dir: &Utf8Path,
) -> (SnapshotSummary, Option<SnapshotMetadata>) {
    let mut warnings = Vec::new();
    let metadata = read_metadata(dir)
        .map_err(|warning| warnings.push(warning))
        .ok();
    let archive_path = dir.join(PAYLOAD_FILE);
    let archive_size = fs::metadata(&archive_path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len());
    if archive_size.is_none() {
        warnings.push(SnapshotWarning::MissingArchive);
    }
    let fallback_slug = dir
        .parent()
        .and_then(Utf8Path::file_name)
        .unwrap_or("unknown");

    let summary = SnapshotSummary {
        id: snapshot_id(backup_root, dir),
        dir: dir.to_string(),
        game_slug: metadata
            .as_ref()
            .map_or_else(|| fallback_slug.to_string(), |meta| meta.game_slug.clone()),
        created_at: metadata.as_ref().map(|meta| meta.created_at.clone()),
        kind: metadata.as_ref().map(|meta| meta.kind),
        label: metadata.as_ref().and_then(|meta| meta.label.clone()),
        folder: metadata.as_ref().and_then(|meta| meta.folder.clone()),
        steam_id64: metadata.as_ref().and_then(|meta| meta.steam_id64.clone()),
        file_count: metadata.as_ref().map(|meta| meta.files.len()),
        archive_size,
        integrity: if metadata.is_some() && archive_size.is_some() {
            SnapshotIntegrity::Unchecked
        } else {
            SnapshotIntegrity::Unavailable
        },
        warnings,
    };
    (summary, metadata)
}

/// Lists snapshots in the backup root, newest first.
pub(crate) fn list(
    backup_root: &Utf8Path,
    game_slug: Option<&str>,
) -> anyhow::Result<Vec<SnapshotSummary>> {
    Ok(list_with_metadata(backup_root, game_slug)?
        .into_iter()
        .map(|(summary, _)| summary)
        .collect())
}

/// Like [`list`], with each snapshot's metadata when it is readable.
pub(crate) fn list_with_metadata(
    backup_root: &Utf8Path,
    game_slug: Option<&str>,
) -> anyhow::Result<Vec<(SnapshotSummary, Option<SnapshotMetadata>)>> {
    let mut snapshots = Vec::new();
    for game_dir in subdirectories(backup_root)? {
        if game_slug.is_some_and(|slug| game_dir.file_name() != Some(slug)) {
            continue;
        }
        for dir in subdirectories(&game_dir)? {
            let entry = summarize(backup_root, &dir);
            if game_slug.is_none_or(|slug| entry.0.game_slug == slug) {
                snapshots.push(entry);
            }
        }
    }
    // Directory names are timestamps, so the ID orders by creation time even
    // for snapshots whose metadata is unreadable.
    snapshots.sort_by(|left, right| right.0.id.cmp(&left.0.id));
    Ok(snapshots)
}

/// The newest snapshot of `game_slug` in the backup root whose files are
/// exactly `files` (same paths, sizes and hashes).
pub(crate) fn find_matching(
    backup_root: &Utf8Path,
    game_slug: &str,
    files: &[SnapshotFile],
) -> anyhow::Result<Option<String>> {
    Ok(list_with_metadata(backup_root, Some(game_slug))?
        .into_iter()
        .find(|(summary, metadata)| {
            summary.archive_size.is_some()
                && metadata.as_ref().is_some_and(|meta| meta.files == files)
        })
        .map(|(summary, _)| summary.id))
}

/// Rewrites a snapshot's label. An empty label removes it.
pub(crate) fn set_label(
    backup_root: &Utf8Path,
    reference: &str,
    label: Option<&str>,
) -> anyhow::Result<(SnapshotSummary, SnapshotMetadata)> {
    update_metadata(backup_root, reference, |metadata| {
        metadata.label = label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string);
    })
}

/// Loads a snapshot's metadata, applies `change` and writes it back.
pub(crate) fn update_metadata(
    backup_root: &Utf8Path,
    reference: &str,
    change: impl FnOnce(&mut SnapshotMetadata),
) -> anyhow::Result<(SnapshotSummary, SnapshotMetadata)> {
    let mut snapshot = load(backup_root, reference)?;
    let dir = snapshot
        .archive_path
        .parent()
        .context("snapshot archive has no parent directory")?
        .to_path_buf();
    change(&mut snapshot.metadata);
    write_metadata(&dir, &snapshot.metadata)?;
    let (summary, _) = summarize(backup_root, &dir);
    Ok((summary, snapshot.metadata))
}

fn subdirectories(dir: &Utf8Path) -> anyhow::Result<Vec<Utf8PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("failed to read {dir}")),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_dir() || name.to_string_lossy().starts_with('.') {
            continue;
        }
        if let Ok(path) = Utf8PathBuf::from_path_buf(entry.path()) {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

/// Resolves a snapshot ID (`<game>/<timestamp>`, looked up in the backup root
/// first) or a path to a snapshot directory, its `metadata.json` or its
/// `payload.zip`.
pub(crate) fn resolve_reference(
    backup_root: &Utf8Path,
    reference: &str,
) -> anyhow::Result<Utf8PathBuf> {
    if let Some((game, name)) = reference.split_once('/')
        && !game.is_empty()
        && !name.is_empty()
        && !name.contains(['/', '\\'])
        && !game.starts_with('.')
        && !name.starts_with('.')
    {
        let dir = backup_root.join(game).join(name);
        if dir.is_dir() {
            return Ok(dir);
        }
    }

    let path = Utf8PathBuf::from(reference);
    if path.is_dir() {
        return Ok(path);
    }
    if path.is_file() && matches!(path.file_name(), Some(METADATA_FILE | PAYLOAD_FILE)) {
        return path
            .parent()
            .map(Utf8Path::to_path_buf)
            .context("snapshot path has no parent");
    }
    bail!("snapshot not found: {reference} (not an ID in {backup_root} or a snapshot directory)")
}

/// Loads a snapshot for restoring; fails unless both metadata and archive
/// are present and readable.
pub(crate) fn load(backup_root: &Utf8Path, reference: &str) -> anyhow::Result<LoadedSnapshot> {
    let dir = resolve_reference(backup_root, reference)?;
    let (summary, metadata) = summarize(backup_root, &dir);
    let Some(metadata) = metadata else {
        let reason = match summary.warnings.first() {
            Some(SnapshotWarning::MissingMetadata) => {
                "it has no metadata.json (incomplete snapshot)"
            }
            Some(SnapshotWarning::UnsupportedFormatVersion) => {
                "it was made by an incompatible version"
            }
            _ => "its metadata.json is unreadable",
        };
        bail!("can't use snapshot {}: {reason}", summary.id);
    };
    if summary.archive_size.is_none() {
        bail!("can't use snapshot {}: payload.zip is missing", summary.id);
    }
    Ok(LoadedSnapshot {
        archive_path: dir.join(PAYLOAD_FILE),
        summary,
        metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_dirs_are_unique_within_the_same_millisecond() {
        let root = crate::test_support::temp_dir();
        let now = Utc::now();
        let first = create_snapshot_dir(&root, "ds3", now).unwrap();
        let mut dirs = vec![first];
        for _ in 0..11 {
            dirs.push(create_snapshot_dir(&root, "ds3", now).unwrap());
        }
        assert!(dirs[1].as_str().ends_with("-01"));
        // String order (which listing and quicksave stepping use) is
        // creation order, past the tenth same-millisecond snapshot too.
        let mut sorted = dirs.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, dirs);
    }

    #[test]
    fn ids_are_relative_to_the_backup_root() {
        let root = Utf8Path::new("/b");
        assert_eq!(
            snapshot_id(root, Utf8Path::new("/b/ds3/20000101T000000.000Z")),
            "ds3/20000101T000000.000Z"
        );
        assert_eq!(
            snapshot_id(root, Utf8Path::new("/elsewhere/snap")),
            "/elsewhere/snap"
        );
    }

    #[test]
    fn unversioned_metadata_is_reported_not_parsed() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/20000101T000000Z");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(METADATA_FILE),
            br#"{"slug":"ds3","timestamp":"20000101T000000Z"}"#,
        )
        .unwrap();

        let (summary, metadata) = summarize(&root, &dir);
        assert!(metadata.is_none());
        assert_eq!(
            summary.warnings,
            vec![
                SnapshotWarning::UnsupportedFormatVersion,
                SnapshotWarning::MissingArchive
            ]
        );
        assert_eq!(summary.game_slug, "ds3");
        assert!(
            load(&root, "ds3/20000101T000000Z")
                .unwrap_err()
                .to_string()
                .contains("incompatible version")
        );
    }

    #[test]
    fn ids_are_resolved_in_the_backup_root_before_the_working_directory() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/snap");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(resolve_reference(&root, "ds3/snap").unwrap(), dir);
        assert_eq!(resolve_reference(&root, dir.as_str()).unwrap(), dir);
        assert!(resolve_reference(&root, dir.join(METADATA_FILE).as_str()).is_err());
        assert!(
            resolve_reference(&root, "ds3/missing")
                .unwrap_err()
                .to_string()
                .contains("snapshot not found")
        );
    }
}
