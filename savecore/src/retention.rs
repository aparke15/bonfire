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
    store::{Location, SnapshotStore},
    types::SnapshotSummary,
};
use std::collections::HashMap;

/// Removes (or with `dry_run`, lists) the snapshots of `game_slug` that
/// retention no longer keeps, considering only `kinds`. The caller holds the
/// backup-root lock unless `dry_run`.
pub(crate) fn prune(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
    dry_run: bool,
) -> anyhow::Result<Vec<SnapshotSummary>> {
    let protected = quick::current(store, game_slug)?;
    let mut seen = HashMap::<SnapshotKind, usize>::new();
    let mut removed = Vec::new();
    for entry in store.list(Some(game_slug), Location::Live)? {
        let (summary, Some(metadata)) = (entry.summary, entry.metadata) else {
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
        if !dry_run {
            store.remove_permanently(&entry.id, Location::Live)?;
        }
        removed.push(summary);
    }
    Ok(removed)
}

pub(crate) const AUTOMATIC_KINDS: [SnapshotKind; 3] = [
    SnapshotKind::Quick,
    SnapshotKind::Auto,
    SnapshotKind::Safety,
];
