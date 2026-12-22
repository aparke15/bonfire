//! On-disk snapshot format.
//!
//! A snapshot is a directory, normally `<backup root>/<game>/<timestamp>/`,
//! holding `payload.zip` (the save files, relative to the save directory) and
//! `metadata.json` ([`SnapshotMetadata`]). The metadata is written last, so a
//! directory without it is an incomplete snapshot. Nothing in the metadata
//! points at absolute paths inside the backup root, so the root can be moved.

use crate::{
    archive,
    detect::summary::SLOT_COUNT,
    stable::FileContents,
    store::{SnapshotId, sidecar},
    types::{SnapshotIntegrity, SnapshotSummary, SnapshotWarning},
};
use anyhow::bail;
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};
use std::{collections::BTreeMap, fs, io};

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
    /// The play times of the main save files of a game whose location
    /// Bonfire reads, by path (see [`PlayTimes`]). Each describes the file
    /// in `files` with the same path, read at the same time. Older versions
    /// drop them when they rewrite the metadata; the game's next snapshot
    /// then reads the file from `payload.zip` instead.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "readable_play_times"
    )]
    pub play_times: BTreeMap<String, PlayTimes>,
    pub archive_sha256: String,
    pub app_version: String,
}

/// A main save file's load-menu play times, which tell the game's next
/// snapshot which character was played since (see [`crate::detect`]), so
/// it needn't unzip the file to compare them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayTimes {
    /// The account the file's menu block records, for Elden Ring, whose
    /// detection ignores another account's save.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "steam_id")]
    pub steam_id64: Option<u64>,
    /// Each slot's play time in seconds, or `None` for a slot the load menu
    /// doesn't list, whose play time detection never compares.
    pub seconds_played: [Option<u32>; SLOT_COUNT],
}

/// A SteamID64 as a string, as [`SnapshotMetadata::steam_id64`] has it.
mod steam_id {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub fn serialize<S: Serializer>(id: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        id.map(|id| id.to_string()).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|id| id.parse().map_err(D::Error::custom))
            .transpose()
    }
}

/// [`SnapshotMetadata::play_times`], without the entries that can't be
/// read: they only spare unzipping, so they never make the metadata
/// unreadable.
fn readable_play_times<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, PlayTimes>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Readable<T> {
        Yes(T),
        No(IgnoredAny),
    }
    Ok(
        match Readable::<BTreeMap<String, Readable<PlayTimes>>>::deserialize(deserializer)? {
            Readable::Yes(entries) => entries
                .into_iter()
                .filter_map(|(path, times)| match times {
                    Readable::Yes(times) => Some((path, times)),
                    Readable::No(_) => None,
                })
                .collect(),
            Readable::No(_) => BTreeMap::new(),
        },
    )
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
    metadata.archive_sha256 = archive::write(&dir.join(PAYLOAD_FILE), contents)?;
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
    // Metadata of this version, the usual case, parses in one pass. Only an
    // object, as the version check below never lets an array through.
    if bytes.trim_ascii_start().starts_with(b"{") {
        match serde_json::from_slice::<SnapshotMetadata>(&bytes) {
            Ok(metadata) if metadata.format_version == FORMAT_VERSION => return Ok(metadata),
            Ok(_) => return Err(SnapshotWarning::UnsupportedFormatVersion),
            Err(_) => {}
        }
    }
    // Otherwise the version is checked before the fields, so metadata from
    // another version isn't reported as unreadable.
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
    fn metadata_from_another_version_is_told_apart_from_unreadable_metadata() {
        let root = crate::test_support::temp_dir();
        let valid = serde_json::json!({
            "format_version": FORMAT_VERSION,
            "game_slug": "ds3",
            "game_name": "Dark Souls III",
            "created_at": "2026-11-29T10:15:00.000Z",
            "kind": "quick",
            "label": "before Pontiff",
            "notes": null,
            "steam_id64": null,
            "source_path": "/saves",
            "files": [],
            "archive_sha256": "sha256:00",
            "app_version": "0.1.0-beta.4"
        });
        let with = |key: &str, value: serde_json::Value| {
            let mut metadata = valid.clone();
            metadata[key] = value;
            metadata.to_string()
        };
        let without = |key: &str| {
            let mut metadata = valid.clone();
            metadata.as_object_mut().unwrap().remove(key);
            metadata.to_string()
        };
        let read = |case: usize, json: &str| {
            let dir = root.join(format!("ds3/{case}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(METADATA_FILE), json).unwrap();
            read_metadata(&dir).map(|metadata| metadata.label)
        };
        use SnapshotWarning::{InvalidMetadata as Invalid, UnsupportedFormatVersion as Other};
        let label = || Ok(Some("before Pontiff".to_string()));
        let cases = [
            (valid.to_string(), label()),
            (format!("  \n{valid}"), label()),
            // Another version, whether or not its fields fit this one's.
            (with("format_version", 2.into()), Err(Other)),
            (
                r#"{"format_version":2,"layout":"different"}"#.into(),
                Err(Other),
            ),
            (with("format_version", "1".into()), Err(Other)),
            (with("format_version", 1.5.into()), Err(Other)),
            (with("format_version", u64::MAX.into()), Err(Other)),
            (without("format_version"), Err(Other)),
            // Arrays never had a version to check, even with every field
            // in order.
            (format!("[{valid}]"), Err(Other)),
            (
                concat!(
                    r#"[1,"ds3","Dark Souls III","2026-11-29T10:15:00.000Z","quick","#,
                    r#""before Pontiff",null,null,null,null,0,null,"/saves",[],"#,
                    r#""sha256:00","0.1.0-beta.4"]"#
                )
                .into(),
                Err(Other),
            ),
            // This version, but unreadable.
            (with("kind", "nightly".into()), Err(Invalid)),
            (with("files", "DS30000.sl2".into()), Err(Invalid)),
            (without("game_slug"), Err(Invalid)),
            (r#"{"format_version":1}"#.into(), Err(Invalid)),
            (valid.to_string()[..40].into(), Err(Invalid)),
            (format!("{valid} trailing"), Err(Invalid)),
            (String::new(), Err(Invalid)),
            // A repeated key keeps its last value, as before.
            (
                valid.to_string().replacen('{', r#"{"label":"first","#, 1),
                label(),
            ),
            // Play times, readable or not, never make the metadata
            // unreadable (see `play_times_that_can_t_be_read_are_left_out`).
            (
                with(
                    "play_times",
                    serde_json::json!({"DS30000.sl2": {"seconds_played": vec![1; 10]}}),
                ),
                label(),
            ),
            (with("play_times", "DS30000.sl2".into()), label()),
            (with("play_times", serde_json::Value::Null), label()),
            (
                with("play_times", serde_json::json!({"DS30000.sl2": [1, 2]})),
                label(),
            ),
        ];
        for (case, (json, expected)) in cases.into_iter().enumerate() {
            assert_eq!(read(case, &json), expected, "{json}");
        }
    }

    fn metadata_json() -> serde_json::Value {
        serde_json::json!({
            "format_version": FORMAT_VERSION,
            "game_slug": "elden-ring",
            "game_name": "ELDEN RING",
            "created_at": "2026-12-22T10:15:00.000Z",
            "kind": "quick",
            "label": null,
            "notes": null,
            "attempts": 0,
            "steam_id64": "76561198000000000",
            "source_path": "/saves",
            "files": [
                {"path": "ER0000.sl2", "size": 9, "sha256": "sha256:00"},
                {"path": "ER0000.sl2.bak", "size": 9, "sha256": "sha256:01"}
            ],
            "archive_sha256": "sha256:02",
            "app_version": "0.1.0-beta.4"
        })
    }

    #[test]
    fn play_times_round_trip_by_file_with_empty_slots_as_null() {
        let mut metadata: SnapshotMetadata = serde_json::from_value(metadata_json()).unwrap();
        // Metadata without them, as older versions write it, has none, and
        // writes none.
        assert!(metadata.play_times.is_empty());
        assert_eq!(serde_json::to_value(&metadata).unwrap(), metadata_json());

        let mut seconds_played = [None; SLOT_COUNT];
        seconds_played[0] = Some(310_765);
        seconds_played[6] = Some(0);
        let recorded = PlayTimes {
            steam_id64: Some(76_561_198_000_000_000),
            seconds_played,
        };
        metadata.play_times.insert("ER0000.sl2".into(), recorded);
        metadata.play_times.insert(
            "ER0000.co2".into(),
            PlayTimes {
                steam_id64: None,
                ..recorded
            },
        );
        let json = serde_json::to_value(&metadata).unwrap();
        assert_eq!(
            json["play_times"],
            serde_json::json!({
                "ER0000.co2": {
                    "seconds_played": [310_765, null, null, null, null, null, 0, null, null, null]
                },
                "ER0000.sl2": {
                    "steam_id64": "76561198000000000",
                    "seconds_played": [310_765, null, null, null, null, null, 0, null, null, null]
                }
            })
        );
        let read: SnapshotMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(read, metadata);

        // Written to disk and read back, as every rewrite of the metadata is.
        let root = crate::test_support::temp_dir();
        write_metadata(&root, &metadata).unwrap();
        assert_eq!(read_metadata(&root).unwrap(), metadata);
    }

    #[test]
    fn play_times_that_can_t_be_read_are_left_out() {
        let seconds = |count: usize| serde_json::Value::from(vec![60; count]);
        let mut json = metadata_json();
        json["play_times"] = serde_json::json!({
            "ER0000.sl2": {"steam_id64": "76561198000000000", "seconds_played": seconds(10)},
            "too-few.sl2": {"seconds_played": seconds(9)},
            "too-many.sl2": {"seconds_played": seconds(11)},
            "negative.sl2": {"seconds_played": [-1, null, null, null, null, null, null, null, null, null]},
            "account.sl2": {"steam_id64": "me", "seconds_played": seconds(10)},
            "number.sl2": {"steam_id64": 76_561_198_000_000_000_u64, "seconds_played": seconds(10)},
            "missing.sl2": {"steam_id64": "76561198000000000"},
            "list.sl2": [60, 60],
        });
        let root = crate::test_support::temp_dir();
        fs::write(root.join(METADATA_FILE), json.to_string()).unwrap();
        let metadata = read_metadata(&root).unwrap();
        assert_eq!(
            metadata.play_times,
            BTreeMap::from([(
                "ER0000.sl2".to_string(),
                PlayTimes {
                    steam_id64: Some(76_561_198_000_000_000),
                    seconds_played: [Some(60); SLOT_COUNT],
                }
            )])
        );
    }

    #[test]
    fn the_oldest_metadata_loads_with_defaults_for_newer_fields() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/20261129T101500.000Z");
        fs::create_dir_all(&dir).unwrap();
        let archive_path = dir.join(PAYLOAD_FILE);
        archive::write(
            &archive_path,
            &[("DS30000.sl2".to_string(), b"fake save".to_vec())],
        )
        .unwrap();
        // Written by 0.1.0-beta.1: before `folder`, `location`,
        // `location_source` and `attempts`. Every later field must default.
        let legacy = serde_json::json!({
            "format_version": FORMAT_VERSION,
            "game_slug": "ds3",
            "game_name": "Dark Souls III",
            "created_at": "2026-11-29T10:15:00.000Z",
            "kind": "quick",
            "label": "before Pontiff",
            "notes": null,
            "steam_id64": "76561198000000000",
            "source_path": "/saves",
            "files": [{
                "path": "DS30000.sl2",
                "size": 9,
                "sha256": archive::sha256_bytes(b"fake save")
            }],
            "archive_sha256": archive::sha256_file(&archive_path).unwrap(),
            "app_version": "0.1.0-beta.1"
        });
        fs::write(
            dir.join(METADATA_FILE),
            serde_json::to_vec_pretty(&legacy).unwrap(),
        )
        .unwrap();

        let loaded = load(None, &dir).unwrap();
        assert!(loaded.summary.warnings.is_empty());
        assert_eq!(
            (
                &loaded.metadata.folder,
                &loaded.metadata.location,
                loaded.metadata.location_source,
                loaded.metadata.attempts
            ),
            (&None, &None, None, 0)
        );
        assert!(loaded.metadata.play_times.is_empty());
        assert_eq!(
            (&loaded.summary.location, loaded.summary.attempts),
            (&None, 0)
        );
        assert_eq!(
            verify(&loaded.dir, &loaded.metadata).unwrap(),
            SnapshotIntegrity::Verified
        );

        // A serialized SnapshotSummary from before `location` loads too.
        let mut summary_json = serde_json::to_value(&loaded.summary).unwrap();
        summary_json.as_object_mut().unwrap().remove("location");
        let parsed: SnapshotSummary = serde_json::from_value(summary_json).unwrap();
        assert_eq!(parsed.location, None);
    }
}
