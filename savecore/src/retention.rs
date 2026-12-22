//! Pruning old automatic snapshots.
//!
//! Per game, the newest `[retention]` count of each automatic kind (quick,
//! auto, safety) is kept and older ones are deleted. Never deleted, and not
//! counted: manual snapshots, labeled snapshots, snapshots filed in a
//! folder, the current quicksave (whatever its kind), and anything whose
//! metadata can't be read (incomplete or from another version).
//!
//! Rotated snapshots are deleted permanently, skipping the trash (see
//! `docs/adr/0001-retention-skips-the-trash.md`).

use crate::{
    config::Retention,
    quick,
    snapshot::SnapshotKind,
    store::{Location, LockedSnapshotStore, SnapshotStore, StoredSnapshot},
    types::SnapshotSummary,
};
use std::collections::HashMap;

/// The snapshots of `game_slug` that retention no longer keeps,
/// considering only `kinds`.
pub(crate) fn rotated(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
) -> anyhow::Result<Vec<StoredSnapshot>> {
    let live = store.list(Some(game_slug), Location::Live)?;
    rotated_of(store, game_slug, retention, kinds, live)
}

/// [`rotated`] given the game's live snapshots, as
/// [`SnapshotStore::list`] gives them now.
fn rotated_of(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
    live: Vec<StoredSnapshot>,
) -> anyhow::Result<Vec<StoredSnapshot>> {
    let protected = quick::current_of(store, game_slug, &live)?;
    let mut seen = HashMap::<SnapshotKind, usize>::new();
    let mut rotated = Vec::new();
    for entry in live {
        let Some(metadata) = &entry.metadata else {
            continue;
        };
        let user_label = metadata.label.as_deref().is_some_and(|label| {
            // Older safety snapshots carried an automatic label.
            !(metadata.kind == SnapshotKind::Safety
                && label.starts_with(crate::restore::SAFETY_NOTE_PREFIX))
        });
        if user_label || metadata.folder.is_some() {
            continue;
        }
        let kind = metadata.kind;
        let Some(keep) = retention.keep(kind).filter(|_| kinds.contains(&kind)) else {
            continue;
        };
        let count = seen.entry(kind).or_default();
        *count += 1;
        if *count <= keep || protected.as_ref() == Some(&entry.id) {
            continue;
        }
        rotated.push(entry);
    }
    Ok(rotated)
}

/// Permanently deletes the snapshots of `game_slug` that retention no
/// longer keeps, considering only `kinds`, and returns them.
pub(crate) fn prune(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
) -> anyhow::Result<Vec<SnapshotSummary>> {
    let live = store.list(Some(game_slug), Location::Live)?;
    prune_of(store, game_slug, retention, kinds, live)
}

/// [`prune`] given the game's live snapshots, as [`SnapshotStore::list`]
/// would give them now: with every snapshot written since they were listed.
pub(crate) fn prune_of(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
    live: Vec<StoredSnapshot>,
) -> anyhow::Result<Vec<SnapshotSummary>> {
    let mut removed = Vec::new();
    for entry in rotated_of(store, game_slug, retention, kinds, live)? {
        store.remove_permanently(&entry.id, Location::Live)?;
        removed.push(entry.summary);
    }
    Ok(removed)
}

pub(crate) const AUTOMATIC_KINDS: [SnapshotKind; 3] = [
    SnapshotKind::Quick,
    SnapshotKind::Auto,
    SnapshotKind::Safety,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api, test_support::Fixture, types::QuickRequest};
    use std::fs;

    #[test]
    fn without_a_quick_slot_file_the_newest_quicksave_is_kept() {
        let fixture = Fixture::ds3();
        let quicksave = |contents: &[u8]| {
            fs::write(fixture.save_file(), contents).unwrap();
            api::quicksave(&fixture.ctx(), &QuickRequest::new("ds3"))
                .unwrap()
                .backup
                .snapshot_id
                .unwrap()
        };
        let older = quicksave(b"older");
        let newest = quicksave(b"newest");
        // A newer quicksave that's incomplete counts towards the one kept,
        // but can't be the quick slot.
        let incomplete = quicksave(b"incomplete");
        fs::remove_file(fixture.backup_root.join(&incomplete).join("payload.zip")).unwrap();
        fs::remove_file(fixture.backup_root.join("ds3/quick.json")).unwrap();
        fixture.write_config("[retention]\nquick = 1\n");

        let ctx = fixture.ctx();
        let store = ctx.lock_backup_root().unwrap();
        let retention = &ctx.settings().retention;
        let removed = prune(&store, "ds3", retention, &AUTOMATIC_KINDS).unwrap();
        assert_eq!(
            removed
                .into_iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            [older]
        );
        let live = store.list(Some("ds3"), Location::Live).unwrap();
        assert_eq!(
            live.iter()
                .map(|entry| entry.id.to_string())
                .collect::<Vec<_>>(),
            [incomplete, newest]
        );
    }
}
