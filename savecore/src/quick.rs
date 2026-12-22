//! The per-game quick slot.
//!
//! Quicksaves are ordinary snapshots of kind [`SnapshotKind::Quick`];
//! retention keeps the newest few. The quick slot is recorded in
//! `<backup root>/<game>/quick.json`:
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
struct QuickSlot {
    /// The snapshot's name within the game's folder.
    current: String,
}

impl Sidecar for QuickSlot {
    const FILE_NAME: &'static str = "quick.json";
    const FORMAT_VERSION: u32 = 1;
}

const REPLACE_HINT: &str = "quicksave or select a snapshot to replace the quick slot";

/// The snapshot ID in the quick slot file, if there is one.
pub(crate) fn read_slot(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Option<SnapshotId>> {
    let Some(slot) = store
        .read_sidecar::<QuickSlot>(game_slug)
        .context(REPLACE_HINT)?
    else {
        return Ok(None);
    };
    SnapshotId::new(game_slug, &slot.current)
        .map(Some)
        .with_context(|| {
            format!(
                "{} contains an invalid quick slot; {REPLACE_HINT}",
                QuickSlot::FILE_NAME
            )
        })
}

/// Points the quick slot of the snapshot's game at it.
pub(crate) fn set_current(store: &LockedSnapshotStore<'_>, id: &SnapshotId) -> anyhow::Result<()> {
    store.write_sidecar(
        id.game(),
        &QuickSlot {
            current: id.name().to_string(),
        },
    )
}

/// The snapshot in the quick slot (which may no longer exist), otherwise
/// the newest quicksave.
pub(crate) fn current(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Option<SnapshotId>> {
    if let Some(id) = read_slot(store, game_slug)? {
        return Ok(Some(id));
    }
    Ok(quicksaves(store, game_slug)?
        .into_iter()
        .next()
        .map(|entry| entry.id))
}

/// [`current`] given the game's live snapshots, newest first.
pub(crate) fn current_of(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    live: &[StoredSnapshot],
) -> anyhow::Result<Option<SnapshotId>> {
    if let Some(id) = read_slot(store, game_slug)? {
        return Ok(Some(id));
    }
    Ok(live
        .iter()
        .find(|entry| is_quicksave(entry))
        .map(|entry| entry.id.clone()))
}

/// Forgets the quick slot if it is `id` (which is going away), so
/// quickload falls back to the newest quicksave.
pub(crate) fn clear_if_current(
    store: &LockedSnapshotStore<'_>,
    id: &SnapshotId,
) -> anyhow::Result<()> {
    if read_slot(store, id.game()).ok().flatten().as_ref() == Some(id) {
        store.remove_sidecar::<QuickSlot>(id.game())?;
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
        .filter(is_quicksave)
        .collect())
}

/// Whether `entry` is a complete quicksave.
pub(crate) fn is_quicksave(entry: &StoredSnapshot) -> bool {
    entry.summary.kind == Some(SnapshotKind::Quick) && entry.summary.archive_size.is_some()
}

/// Resolves a selection to the snapshot ID it names.
pub(crate) fn resolve_selection(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    selection: &QuickSelection,
) -> anyhow::Result<SnapshotId> {
    let quicksaves = || quicksaves(store, game_slug);
    let no_quicksaves = || format!("no quicksaves for {game_slug} yet");
    let current = || current(store, game_slug)?.with_context(no_quicksaves);
    match selection {
        QuickSelection::Snapshot(reference) => {
            let id = match store.resolve(reference)? {
                SnapshotRef::Id(id) if id.game() == game_slug => id,
                _ => bail!("{reference} is not a snapshot of {game_slug} in the backup root"),
            };
            if store.load(&id)?.metadata.game_slug != game_slug {
                bail!("{reference} is not a snapshot of {game_slug} in the backup root");
            }
            Ok(id)
        }
        QuickSelection::Newest => quicksaves()?
            .into_iter()
            .next()
            .map(|entry| entry.id)
            .with_context(no_quicksaves),
        // IDs order quicksaves by age even when the quick slot holds
        // a different kind of snapshot.
        QuickSelection::Older => {
            let current = current()?;
            quicksaves()?
                .into_iter()
                .find(|entry| entry.id < current)
                .map(|entry| entry.id)
                .with_context(|| format!("no quicksave older than {current}"))
        }
        QuickSelection::Newer => {
            let current = current()?;
            quicksaves()?
                .into_iter()
                .rfind(|entry| entry.id > current)
                .map(|entry| entry.id)
                .with_context(|| format!("no quicksave newer than {current}"))
        }
    }
}
