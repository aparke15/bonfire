//! Pruning old automatic snapshots.
//!
//! Per game, the newest `[retention]` count of each automatic kind (quick,
//! auto, safety) is kept and older ones are deleted. Never deleted, and not
//! counted: manual snapshots, labeled snapshots, snapshots filed in a
//! folder, the current quicksave (whatever its kind), and anything whose
//! metadata can't be read (incomplete or from another version).

use crate::{
    config::Retention,
    quick,
    snapshot::SnapshotKind,
    store::{Location, SnapshotStore},
    types::SnapshotSummary,
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use std::{collections::HashMap, fs};

/// Removes (or with `dry_run`, lists) the snapshots of `game_slug` that
/// retention no longer keeps, considering only `kinds`. The caller holds the
/// backup-root lock unless `dry_run`.
pub(crate) fn prune(
    backup_root: &Utf8Path,
    game_slug: &str,
    retention: &Retention,
    kinds: &[SnapshotKind],
    dry_run: bool,
) -> anyhow::Result<Vec<SnapshotSummary>> {
    let store = SnapshotStore::new(backup_root);
    let protected = quick::current(&store, game_slug)?;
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
            remove_snapshot_dir(backup_root, game_slug, &summary)?;
        }
        removed.push(summary);
    }
    Ok(removed)
}

fn remove_snapshot_dir(
    backup_root: &Utf8Path,
    game_slug: &str,
    summary: &SnapshotSummary,
) -> anyhow::Result<()> {
    let dir = Utf8PathBuf::from(&summary.dir);
    // Listing only yields `<root>/<game>/<name>`; check anyway before a
    // recursive delete.
    if dir.parent() != Some(backup_root.join(game_slug).as_path()) {
        bail!("refusing to delete {dir}: not a snapshot directory of {game_slug}");
    }
    fs::remove_dir_all(&dir).with_context(|| format!("failed to delete snapshot {}", summary.id))
}

pub(crate) const AUTOMATIC_KINDS: [SnapshotKind; 3] = [
    SnapshotKind::Quick,
    SnapshotKind::Auto,
    SnapshotKind::Safety,
];
