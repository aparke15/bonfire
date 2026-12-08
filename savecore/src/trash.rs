//! The trash: deleted snapshots wait here before they are gone for good.
//!
//! The trash is a location in the snapshot store, not a separate store: a
//! trashed snapshot keeps its ID, and restoring it moves it back unchanged.
//! These are the rules on top: deleting the quickload slot clears it, and
//! trash older than `[retention] trash_days` is emptied whenever snapshots
//! are written or pruned.

use crate::{
    quick,
    store::{Location, LockedSnapshotStore, SnapshotId, SnapshotStore},
    types::{SnapshotSummary, TrashEntry},
};
use anyhow::bail;
use chrono::{DateTime, Duration, SecondsFormat, Utc};

/// Moves a live snapshot to the trash. If it was the quickload slot,
/// quickload falls back to the newest quicksave.
pub(crate) fn move_to_trash(
    store: &LockedSnapshotStore<'_>,
    id: &SnapshotId,
    now: DateTime<Utc>,
) -> anyhow::Result<SnapshotSummary> {
    let summary = store.trash(id, now)?;
    quick::clear_if_current(store, id)?;
    Ok(summary)
}

/// The trashed snapshots of one game or all, most recently trashed first.
pub(crate) fn list(
    store: &SnapshotStore<'_>,
    game_slug: Option<&str>,
    trash_days: u32,
) -> anyhow::Result<Vec<TrashEntry>> {
    let mut entries = store
        .list(game_slug, Location::Trash)?
        .into_iter()
        .map(|entry| {
            let expires_at = entry
                .trashed_at
                .filter(|_| trash_days > 0)
                .map(|at| at + Duration::days(i64::from(trash_days)));
            TrashEntry {
                summary: entry.summary,
                trashed_at: entry.trashed_at.map(rfc3339),
                expires_at: expires_at.map(rfc3339),
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| {
        right
            .trashed_at
            .cmp(&left.trashed_at)
            .then_with(|| right.summary.id.cmp(&left.summary.id))
    });
    Ok(entries)
}

fn rfc3339(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The trashed snapshots [`delete_forever`] deletes: the given IDs, or
/// everything in the trash of one game or all, most recently trashed first.
/// Fails, before anything is deleted, if a given ID is not in that trash.
pub(crate) fn select(
    store: &SnapshotStore<'_>,
    game_slug: Option<&str>,
    ids: Option<&[SnapshotId]>,
) -> anyhow::Result<Vec<SnapshotId>> {
    if let Some(ids) = ids
        && let Some(missing) = ids.iter().find(|id| {
            !store.contains(id, Location::Trash) || game_slug.is_some_and(|game| id.game() != game)
        })
    {
        bail!("{missing} is not in the trash");
    }
    let mut entries = store
        .list(game_slug, Location::Trash)?
        .into_iter()
        .filter(|entry| ids.is_none_or(|ids| ids.contains(&entry.id)))
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| {
        right
            .trashed_at
            .cmp(&left.trashed_at)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok(entries.into_iter().map(|entry| entry.id).collect())
}

/// Permanently deletes the trashed snapshots [`select`] picks. Returns the
/// IDs deleted, in that order.
pub(crate) fn delete_forever(
    store: &LockedSnapshotStore<'_>,
    game_slug: Option<&str>,
    ids: Option<&[SnapshotId]>,
) -> anyhow::Result<Vec<SnapshotId>> {
    let selected = select(store, game_slug, ids)?;
    for id in &selected {
        store.remove_permanently(id, Location::Trash)?;
    }
    Ok(selected)
}

/// Deletes trash older than `trash_days` (0 keeps it forever). Entries
/// without a readable trash date are kept.
pub(crate) fn purge_expired(
    store: &LockedSnapshotStore<'_>,
    game_slug: Option<&str>,
    trash_days: u32,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<SnapshotId>> {
    if trash_days == 0 {
        return Ok(Vec::new());
    }
    let mut purged = Vec::new();
    for entry in store.list(game_slug, Location::Trash)? {
        let expired = entry
            .trashed_at
            .is_some_and(|at| at + Duration::days(i64::from(trash_days)) <= now);
        if expired {
            store.remove_permanently(&entry.id, Location::Trash)?;
            purged.push(entry.id);
        }
    }
    Ok(purged)
}
