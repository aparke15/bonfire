//! On-disk snapshot format.
//!
//! A snapshot is a directory, normally `<backup root>/<game>/<timestamp>/`,
//! holding `payload.zip` (the save files, relative to the save directory) and
//! `metadata.json` ([`SnapshotMetadata`]). The metadata is written last, so a
//! directory without it is an incomplete snapshot. Nothing in the metadata
//! points at absolute paths inside the backup root, so the root can be moved.

use crate::{
    archive,
    stable::FileContents,
    store::{SnapshotId, sidecar},
    types::{SnapshotIntegrity, SnapshotSummary, SnapshotWarning},
};
use anyhow::bail;
use camino::{Utf8Path, Utf8PathBuf};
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

/// Where a snapshot's location came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationSource {
    /// Typed by the player.
    Player,
    /// Read from the save when the snapshot was taken (see
    /// [`crate::characters::detect_location`]).
    Detected,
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
    /// The free-text in-game location (see [`crate::locations`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// Where `location` came from. `None` with a location means the player
    /// typed it (snapshots from before detection).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location_source: Option<LocationSource>,
    /// How many times this snapshot has been quickloaded.
    #[serde(default)]
    pub attempts: u32,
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
    pub dir: Utf8PathBuf,
    pub summary: SnapshotSummary,
    pub metadata: SnapshotMetadata,
    pub archive_path: Utf8PathBuf,
}

/// Writes a complete snapshot into the empty directory `dir`: the payload
/// first, then `metadata.json` last, with the payload's checksum filled in.
/// Returns the metadata as written.
pub(crate) fn write(
    dir: &Utf8Path,
    contents: &FileContents,
    mut metadata: SnapshotMetadata,
) -> anyhow::Result<SnapshotMetadata> {
    let archive_path = dir.join(PAYLOAD_FILE);
    archive::write(&archive_path, contents)?;
    metadata.archive_sha256 = archive::sha256_file(&archive_path)?;
    write_metadata(dir, &metadata)?;
    Ok(metadata)
}

/// Replaces the snapshot's `metadata.json` atomically.
pub(crate) fn write_metadata(dir: &Utf8Path, metadata: &SnapshotMetadata) -> anyhow::Result<()> {
    sidecar::write_json(&dir.join(METADATA_FILE), metadata)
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

/// Summarizes a snapshot directory without hashing anything. `id` is the
/// snapshot's ID when it is in the backup root; a loose snapshot is
/// identified by its directory path.
pub(crate) fn summarize(
    id: Option<&SnapshotId>,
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
    let fallback_slug = match id {
        Some(id) => id.game(),
        None => dir
            .parent()
            .and_then(Utf8Path::file_name)
            .unwrap_or("unknown"),
    };

    let summary = SnapshotSummary {
        id: id.map_or_else(|| dir.to_string(), ToString::to_string),
        dir: dir.to_string(),
        game_slug: metadata
            .as_ref()
            .map_or_else(|| fallback_slug.to_string(), |meta| meta.game_slug.clone()),
        created_at: metadata.as_ref().map(|meta| meta.created_at.clone()),
        kind: metadata.as_ref().map(|meta| meta.kind),
        label: metadata.as_ref().and_then(|meta| meta.label.clone()),
        folder: metadata.as_ref().and_then(|meta| meta.folder.clone()),
        location: metadata.as_ref().and_then(|meta| meta.location.clone()),
        attempts: metadata.as_ref().map_or(0, |meta| meta.attempts),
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

/// Hashes the payload and compares it with the metadata.
pub(crate) fn verify(
    dir: &Utf8Path,
    metadata: &SnapshotMetadata,
) -> anyhow::Result<SnapshotIntegrity> {
    Ok(
        if archive::sha256_file(&dir.join(PAYLOAD_FILE))? == metadata.archive_sha256 {
            SnapshotIntegrity::Verified
        } else {
            SnapshotIntegrity::Mismatch
        },
    )
}

/// Loads the snapshot in `dir` for restoring; fails unless both metadata
/// and archive are present and readable.
pub(crate) fn load(id: Option<&SnapshotId>, dir: &Utf8Path) -> anyhow::Result<LoadedSnapshot> {
    let (summary, metadata) = summarize(id, dir);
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
        dir: dir.to_path_buf(),
        archive_path: dir.join(PAYLOAD_FILE),
        summary,
        metadata,
    })
}

/// The directory of a loose snapshot: `path` itself, or the directory of
/// its `metadata.json` or `payload.zip`.
pub(crate) fn loose_dir(path: &Utf8Path) -> Option<Utf8PathBuf> {
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    if path.is_file() && matches!(path.file_name(), Some(METADATA_FILE | PAYLOAD_FILE)) {
        return path.parent().map(Utf8Path::to_path_buf);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let (summary, metadata) = summarize(None, &dir);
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
            load(None, &dir)
                .unwrap_err()
                .to_string()
                .contains("incompatible version")
        );
    }

    #[test]
    fn old_metadata_without_location_loads_as_none() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/20261129T101500.000Z");
        fs::create_dir_all(&dir).unwrap();
        let archive_path = dir.join(PAYLOAD_FILE);
        archive::write(
            &archive_path,
            &[("DS30000.sl2".to_string(), b"fake save".to_vec())],
        )
        .unwrap();
        let sha = archive::sha256_file(&archive_path).unwrap();
        // Metadata written before `location` (and `folder`) existed.
        let legacy = serde_json::json!({
            "format_version": FORMAT_VERSION,
            "game_slug": "ds3",
            "game_name": "Dark Souls III",
            "created_at": "2026-11-29T10:15:00.000Z",
            "kind": "manual",
            "label": "before Pontiff",
            "notes": null,
            "steam_id64": "76561198000000000",
            "source_path": "/saves",
            "files": [{
                "path": "DS30000.sl2",
                "size": 9,
                "sha256": "sha256:0000"
            }],
            "archive_sha256": sha,
            "app_version": "0.1.0-beta.1"
        });
        fs::write(
            dir.join(METADATA_FILE),
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .unwrap();

        let loaded = load(None, &dir).unwrap();
        assert!(loaded.summary.warnings.is_empty());
        assert_eq!(loaded.summary.location, None);
        assert_eq!(loaded.metadata.location, None);
        assert_eq!(loaded.metadata.folder, None);
        assert_eq!(
            verify(&loaded.dir, &loaded.metadata).unwrap(),
            SnapshotIntegrity::Verified
        );

        // Serialized SnapshotSummary from before `location` existed also loads.
        let mut summary_json = serde_json::to_value(&loaded.summary).unwrap();
        summary_json.as_object_mut().unwrap().remove("location");
        let parsed: SnapshotSummary = serde_json::from_value(summary_json).unwrap();
        assert_eq!(parsed.location, None);
    }

    #[test]
    fn metadata_without_attempts_field_defaults_to_zero() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/20261211T100000.000Z");
        fs::create_dir_all(&dir).unwrap();
        let archive_path = dir.join(PAYLOAD_FILE);
        let contents = vec![("DS30000.sl2".to_string(), b"old save".to_vec())];
        archive::write(&archive_path, &contents).unwrap();
        let archive_sha256 = archive::sha256_file(&archive_path).unwrap();
        let file_sha256 = archive::sha256_bytes(b"old save");

        let legacy_json = serde_json::json!({
            "format_version": FORMAT_VERSION,
            "game_slug": "ds3",
            "game_name": "Dark Souls III",
            "created_at": "2026-12-11T10:00:00.000Z",
            "kind": "quick",
            "label": "Before Pontiff",
            "notes": null,
            "steam_id64": "76561198000000000",
            "source_path": "/saves",
            "files": [
                {
                    "path": "DS30000.sl2",
                    "size": 8,
                    "sha256": file_sha256,
                }
            ],
            "archive_sha256": archive_sha256,
            "app_version": "0.1.0-beta.2",
        });
        fs::write(
            dir.join(METADATA_FILE),
            serde_json::to_vec_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let (summary, metadata) = summarize(None, &dir);
        assert!(summary.warnings.is_empty(), "{:?}", summary.warnings);
        assert_eq!(summary.attempts, 0);
        let metadata = metadata.expect("legacy metadata should parse");
        assert_eq!(metadata.attempts, 0);

        let loaded = load(None, &dir).expect("legacy snapshot should load");
        assert_eq!(loaded.summary.attempts, 0);
        assert_eq!(loaded.metadata.attempts, 0);
        assert_eq!(
            verify(&loaded.dir, &loaded.metadata).unwrap(),
            SnapshotIntegrity::Verified
        );
    }
}
