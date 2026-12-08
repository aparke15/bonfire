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
    store::{Location, SnapshotId, SnapshotRef, SnapshotStore, StoredSnapshot},
    types::QuickSelection,
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::{fs, io};

pub const POINTER_FILE: &str = "quick.json";
const POINTER_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct Pointer {
    format_version: u32,
    current: String,
}

fn pointer_path(backup_root: &Utf8Path, game_slug: &str) -> Utf8PathBuf {
    backup_root.join(game_slug).join(POINTER_FILE)
}

/// The snapshot ID the pointer file names, if there is one.
fn read_pointer(backup_root: &Utf8Path, game_slug: &str) -> anyhow::Result<Option<SnapshotId>> {
    let path = pointer_path(backup_root, game_slug);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("failed to read {path}")),
    };
    let pointer: Pointer = serde_json::from_slice(&bytes).with_context(|| {
        format!("{path} is unreadable; quicksave or select a quicksave to replace it")
    })?;
    match SnapshotId::new(game_slug, &pointer.current) {
        Ok(id) if pointer.format_version == POINTER_VERSION => Ok(Some(id)),
        _ => bail!(
            "{path} is not a valid quicksave pointer; quicksave or select a quicksave to replace it"
        ),
    }
}

/// Points the quick slot of the snapshot's game at it.
pub(crate) fn set_current(backup_root: &Utf8Path, id: &SnapshotId) -> anyhow::Result<()> {
    let path = pointer_path(backup_root, id.game());
    let partial = path.with_extension("json.partial");
    let pointer = Pointer {
        format_version: POINTER_VERSION,
        current: id.name().to_string(),
    };
    fs::write(&partial, serde_json::to_vec_pretty(&pointer)?)
        .with_context(|| format!("failed to write {partial}"))?;
    fs::rename(&partial, &path).with_context(|| format!("failed to move {partial} into place"))
}

/// The snapshot quickload restores: the pointer's target (which may no
/// longer exist), otherwise the newest quicksave.
pub(crate) fn current(
    backup_root: &Utf8Path,
    game_slug: &str,
) -> anyhow::Result<Option<SnapshotId>> {
    if let Some(id) = read_pointer(backup_root, game_slug)? {
        return Ok(Some(id));
    }
    Ok(quicksaves(backup_root, game_slug)?
        .into_iter()
        .next()
        .map(|entry| entry.id))
}

/// Forgets the quickload slot if it is `id` (which is going away), so
/// quickload falls back to the newest quicksave.
pub(crate) fn clear_if_current(backup_root: &Utf8Path, id: &SnapshotId) -> anyhow::Result<()> {
    if read_pointer(backup_root, id.game()).ok().flatten().as_ref() == Some(id) {
        let path = pointer_path(backup_root, id.game());
        fs::remove_file(&path).with_context(|| format!("failed to remove {path}"))?;
    }
    Ok(())
}

/// The game's complete quicksaves, newest first.
pub(crate) fn quicksaves(
    backup_root: &Utf8Path,
    game_slug: &str,
) -> anyhow::Result<Vec<StoredSnapshot>> {
    Ok(SnapshotStore::new(backup_root)
        .list(Some(game_slug), Location::Live)?
        .into_iter()
        .filter(|entry| {
            entry.summary.kind == Some(SnapshotKind::Quick) && entry.summary.archive_size.is_some()
        })
        .collect())
}

/// Resolves a selection to the snapshot ID it names.
pub(crate) fn resolve_selection(
    backup_root: &Utf8Path,
    game_slug: &str,
    selection: &QuickSelection,
) -> anyhow::Result<SnapshotId> {
    let quicksaves = quicksaves(backup_root, game_slug)?;
    let newest = || {
        quicksaves
            .first()
            .map(|entry| entry.id.clone())
            .with_context(|| format!("no quicksaves for {game_slug} yet"))
    };
    let current = current(backup_root, game_slug)?;
    // The store keeps IDs in creation order, so they order quicksaves by age
    // even when the current snapshot isn't a quicksave itself.
    match (selection, current) {
        (QuickSelection::Snapshot(reference), _) => {
            let store = SnapshotStore::new(backup_root);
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
