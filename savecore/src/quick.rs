//! The per-game "current quicksave" pointer.
//!
//! Quicksaves are ordinary snapshots of kind [`SnapshotKind::Quick`];
//! retention keeps the newest few, which act as rotating quick slots. Which
//! one quickload restores is recorded in `<backup root>/<game>/quick.json`:
//!
//! ```json
//! { "format_version": 1, "current": "20261128T101500.123Z" }
//! ```
//!
//! `current` is the snapshot's directory name inside the game's folder, so
//! the backup root can be moved. Quicksave points it at the new snapshot; the
//! user can point it at any other snapshot of the game (an older quicksave,
//! or a manual snapshot to practice from). Without the file, the newest
//! quicksave is current. Retention never prunes the current snapshot.

use crate::{
    snapshot::SnapshotKind,
    store::{
        Location, LockedSnapshotStore, Sidecar, SnapshotId, SnapshotRef, SnapshotStore,
        StoredSnapshot,
    },
    types::QuickSelection,
};
use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

/// `quick.json`.
#[derive(Debug, Serialize, Deserialize)]
struct Pointer {
    /// The current snapshot's name; its game is the pointer's.
    current: String,
}

impl Sidecar for Pointer {
    const FILE_NAME: &'static str = "quick.json";
    const FORMAT_VERSION: u32 = 1;
}

const REPLACE_HINT: &str = "quicksave or select a quicksave to replace it";

/// The snapshot ID the pointer file names, if there is one.
fn read_pointer(store: &SnapshotStore<'_>, game_slug: &str) -> anyhow::Result<Option<SnapshotId>> {
    let Some(pointer) = store
        .read_sidecar::<Pointer>(game_slug)
        .context(REPLACE_HINT)?
    else {
        return Ok(None);
    };
    SnapshotId::new(game_slug, &pointer.current)
        .map(Some)
        .with_context(|| {
            format!(
                "{} is not a valid quicksave pointer; {REPLACE_HINT}",
                Pointer::FILE_NAME
            )
        })
}

/// Points the quick slot of the snapshot's game at it.
pub(crate) fn set_current(store: &LockedSnapshotStore<'_>, id: &SnapshotId) -> anyhow::Result<()> {
    store.write_sidecar(
        id.game(),
        &Pointer {
            current: id.name().to_string(),
        },
    )
}

/// The snapshot quickload restores: the pointer's target (which may no
/// longer exist), otherwise the newest quicksave.
pub(crate) fn current(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Option<SnapshotId>> {
    if let Some(id) = read_pointer(store, game_slug)? {
        return Ok(Some(id));
    }
    Ok(quicksaves(store, game_slug)?
        .into_iter()
        .next()
        .map(|entry| entry.id))
}

/// Forgets the quickload slot if it is `id` (which is going away), so
/// quickload falls back to the newest quicksave.
pub(crate) fn clear_if_current(
    store: &LockedSnapshotStore<'_>,
    id: &SnapshotId,
) -> anyhow::Result<()> {
    if read_pointer(store, id.game()).ok().flatten().as_ref() == Some(id) {
        store.remove_sidecar::<Pointer>(id.game())?;
    }
    Ok(())
}

/// The game's complete quicksaves, newest first.
pub(crate) fn quicksaves(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Vec<StoredSnapshot>> {
    Ok(store
        .list(Some(game_slug), Location::Live)?
        .into_iter()
        .filter(|entry| {
            entry.summary.kind == Some(SnapshotKind::Quick) && entry.summary.archive_size.is_some()
        })
        .collect())
}

/// Resolves a selection to the snapshot ID it names.
pub(crate) fn resolve_selection(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    selection: &QuickSelection,
) -> anyhow::Result<SnapshotId> {
    let quicksaves = quicksaves(store, game_slug)?;
    let newest = || {
        quicksaves
            .first()
            .map(|entry| entry.id.clone())
            .with_context(|| format!("no quicksaves for {game_slug} yet"))
    };
    let current = current(store, game_slug)?;
    // The store keeps IDs in creation order, so they order quicksaves by age
    // even when the current snapshot isn't a quicksave itself.
    match (selection, current) {
        (QuickSelection::Snapshot(reference), _) => {
            let id = match store.resolve(reference)? {
                SnapshotRef::Id(id) if id.game() == game_slug => id,
                _ => bail!("{reference} is not a snapshot of {game_slug} in the backup root"),
            };
            if store.load(&id)?.metadata.game_slug != game_slug {
                bail!("{reference} is not a snapshot of {game_slug} in the backup root");
            }
            Ok(id)
        }
        (QuickSelection::Newest, _) | (_, None) => newest(),
        (QuickSelection::Older, Some(current)) => quicksaves
            .iter()
            .find(|entry| entry.id < current)
            .map(|entry| entry.id.clone())
            .with_context(|| format!("no quicksave older than {current}")),
        (QuickSelection::Newer, Some(current)) => quicksaves
            .iter()
            .rev()
            .find(|entry| entry.id > current)
            .map(|entry| entry.id.clone())
            .with_context(|| format!("no quicksave newer than {current}")),
    }
}
