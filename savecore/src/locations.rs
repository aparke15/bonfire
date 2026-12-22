//! Locations: optional free-text place names on snapshots (say "Altus Plateau"
//! or "Stormveil Castle"), independent of folders.
//!
//! A snapshot's location lives in its own metadata (`location`), so setting or
//! renaming it never touches `payload.zip`. Unlike folders, locations have no
//! sidecar file and do not protect automatic snapshots from retention. Names
//! are trimmed and compared ignoring letter case for grouping; the first
//! spelling seen (in creation order) is shown.
//!
//! A new snapshot of a game Bonfire can read a location from gets one
//! detected from the save (see [`crate::characters::detect_location`]),
//! unless the player typed one. Setting or renaming a location makes it the
//! player's ([`LocationSource`]).

use crate::{
    snapshot::LocationSource,
    store::{Location as StoreLocation, LockedSnapshotStore, SnapshotId, SnapshotStore},
    types::{LocationInfo, RenameLocationResult, SetLocationResult, SnapshotSummary},
};
use anyhow::bail;

/// Trims a location value. Returns `None` when absent or empty after trimming
/// (which clears the location).
pub fn normalize(location: Option<&str>) -> Option<String> {
    location
        .map(str::trim)
        .filter(|location| !location.is_empty())
        .map(str::to_string)
}

/// Whether two location names refer to the same location: names ignore letter
/// case and surrounding spaces.
pub fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// Groups `snapshots`' locations ignoring letter case and counts them, keeping
/// the first spelling seen in creation order (oldest snapshot first).
pub fn summarize(snapshots: &[SnapshotSummary]) -> Vec<LocationInfo> {
    let mut ordered: Vec<&SnapshotSummary> = snapshots.iter().collect();
    ordered.sort_by(|left, right| left.id.cmp(&right.id));
    summarize_ordered(ordered.into_iter())
}

fn summarize_ordered<'a>(
    snapshots: impl Iterator<Item = &'a SnapshotSummary>,
) -> Vec<LocationInfo> {
    let mut locations: Vec<LocationInfo> = Vec::new();
    for snapshot in snapshots {
        let Some(location) = normalize(snapshot.location.as_deref()) else {
            continue;
        };
        match locations
            .iter_mut()
            .find(|info| same_name(&info.name, &location))
        {
            Some(info) => info.snapshot_count += 1,
            None => locations.push(LocationInfo {
                name: location,
                snapshot_count: 1,
            }),
        }
    }
    locations
}

/// Every location in use on live snapshots of `game_slug`, grouped ignoring
/// letter case with counts, showing the first spelling seen (creation order).
pub(crate) fn list(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Vec<LocationInfo>> {
    // `store.list` returns newest first; reversing visits oldest first so the
    // first spelling used is kept.
    let entries = store.list(Some(game_slug), StoreLocation::Live)?;
    Ok(summarize_ordered(
        entries.iter().rev().map(|entry| &entry.summary),
    ))
}

/// Sets or (with `None` or an empty value) clears the location of one or more
/// live snapshots belonging to the same game. Validates every snapshot before
/// writing any of them.
pub(crate) fn set(
    store: &LockedSnapshotStore<'_>,
    ids: &[SnapshotId],
    location: Option<&str>,
) -> anyhow::Result<SetLocationResult> {
    let Some(first) = ids.first() else {
        bail!("choose at least one snapshot");
    };
    let mut unique = Vec::with_capacity(ids.len());
    for id in ids {
        if id.game() != first.game() {
            bail!(
                "all snapshots must belong to the same game ({} is not in {})",
                id,
                first.game()
            );
        }
        if !unique.contains(id) {
            unique.push(id.clone());
        }
    }
    for id in &unique {
        store.load(id)?;
    }
    let location = normalize(location);
    let mut snapshots = Vec::with_capacity(unique.len());
    for id in &unique {
        let updated = store.update_metadata(id, |metadata| {
            metadata.location = location.clone();
            metadata.location_source = location.as_ref().map(|_| LocationSource::Player);
        })?;
        snapshots.push(updated.summary);
    }
    Ok(SetLocationResult {
        location,
        snapshots,
    })
}

/// Renames a location across every snapshot of `game_slug`, including
/// snapshots in the trash. Matching ignores letter case and surrounding
/// spaces. Renaming onto another existing location merges into it, keeping its
/// first spelling; a case-only rename updates to the new spelling.
pub(crate) fn rename(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    from: &str,
    to: &str,
) -> anyhow::Result<RenameLocationResult> {
    let Some(from) = normalize(Some(from)) else {
        bail!("a location name can't be empty");
    };
    let Some(to) = normalize(Some(to)) else {
        bail!("a location name can't be empty");
    };
    let live = store.list(Some(game_slug), StoreLocation::Live)?;
    let trashed = store.list(Some(game_slug), StoreLocation::Trash)?;

    let live_matches: Vec<_> = live
        .iter()
        .filter(|entry| {
            entry
                .summary
                .location
                .as_deref()
                .is_some_and(|loc| same_name(loc, &from))
        })
        .collect();
    let trash_matches: Vec<_> = trashed
        .iter()
        .filter(|entry| {
            entry
                .summary
                .location
                .as_deref()
                .is_some_and(|loc| same_name(loc, &from))
        })
        .collect();

    if live_matches.is_empty() && trash_matches.is_empty() {
        bail!("{game_slug} has no snapshots at location {from:?}");
    }

    // When merging into a different existing location, keep its first spelling
    // (live snapshots in creation order first, then trash in creation order).
    // A case-only rename (`same_name(&from, &to)`) takes the requested spelling.
    let target = if same_name(&from, &to) {
        to
    } else {
        live.iter()
            .rev()
            .chain(trashed.iter().rev())
            .filter_map(|entry| normalize(entry.summary.location.as_deref()))
            .find(|loc| same_name(loc, &to))
            .unwrap_or(to)
    };

    let mut updated = 0;
    for (location, matches) in [
        (StoreLocation::Live, live_matches),
        (StoreLocation::Trash, trash_matches),
    ] {
        for entry in matches {
            store.update_metadata_in(&entry.id, location, |metadata| {
                metadata.location = Some(target.clone());
                metadata.location_source = Some(LocationSource::Player);
            })?;
            updated += 1;
        }
    }

    Ok(RenameLocationResult {
        location: target,
        updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SnapshotIntegrity;

    fn summary(id: &str, location: Option<&str>) -> SnapshotSummary {
        SnapshotSummary {
            id: id.into(),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind: None,
            label: None,
            folder: None,
            location: location.map(str::to_string),
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn normalize_trims_and_clears_empty_values() {
        assert_eq!(
            normalize(Some("  Altus Plateau  ")).as_deref(),
            Some("Altus Plateau")
        );
        assert_eq!(normalize(Some("")), None);
        assert_eq!(normalize(Some("   \t\n ")), None);
        assert_eq!(normalize(None), None);
    }

    #[test]
    fn summarize_groups_case_insensitively_and_keeps_first_spelling() {
        // Passed newest-first (as `list_snapshots` returns them); creation
        // order is `1`, `2`, `3`.
        let snapshots = vec![
            summary("ds3/20261213T000003.000Z", Some("altus plateau")),
            summary("ds3/20261213T000002.000Z", Some("Stormhill")),
            summary("ds3/20261213T000001.000Z", Some("Altus Plateau")),
            summary("ds3/20261213T000000.000Z", None),
        ];

        assert_eq!(
            summarize(&snapshots),
            vec![
                LocationInfo {
                    name: "Altus Plateau".into(),
                    snapshot_count: 2,
                },
                LocationInfo {
                    name: "Stormhill".into(),
                    snapshot_count: 1,
                },
            ]
        );
    }

    #[test]
    fn rename_only_touches_the_named_game() {
        use crate::snapshot::{FORMAT_VERSION, SnapshotKind, SnapshotMetadata};
        use chrono::Utc;
        use std::time::Duration;

        let root = crate::test_support::temp_dir();
        let store = LockedSnapshotStore::acquire(&root, Duration::ZERO).unwrap();
        let now = Utc::now();
        let make = |game: &str, location: &str| {
            let metadata = SnapshotMetadata {
                format_version: FORMAT_VERSION,
                game_slug: game.into(),
                game_name: game.into(),
                created_at: "2026-12-13T00:00:00.000Z".into(),
                kind: SnapshotKind::Manual,
                label: None,
                notes: None,
                folder: None,
                location: Some(location.into()),
                location_source: None,
                attempts: 0,
                steam_id64: None,
                source_path: "/saves".into(),
                files: Vec::new(),
                play_times: Default::default(),
                archive_sha256: String::new(),
                app_version: "test".into(),
            };
            let contents = vec![("save.sl2".to_string(), b"save".to_vec())];
            store.create(game, now, &contents, metadata).unwrap().0
        };

        let ds3_id = make("ds3", "Altus Plateau");
        let er_id = make("elden-ring", "Altus Plateau");

        let renamed = rename(&store, "ds3", "altus plateau", "Leyndell").unwrap();
        assert_eq!(
            renamed,
            RenameLocationResult {
                location: "Leyndell".into(),
                updated: 1,
            }
        );
        assert_eq!(
            store.load(&ds3_id).unwrap().metadata.location.as_deref(),
            Some("Leyndell")
        );
        assert_eq!(
            store.load(&er_id).unwrap().metadata.location.as_deref(),
            Some("Altus Plateau")
        );
    }
}
