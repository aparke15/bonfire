//! Folders: one level of named groups per game for organizing snapshots
//! (say "Bosses" or "Any%").
//!
//! A snapshot's folder is stored in its own metadata (`folder`), so moving
//! a snapshot never moves files. The game's folder list lives in
//! `<backup root>/<game>/folders.json`, which keeps empty folders and their
//! order; a folder a snapshot names that is missing from the list still
//! shows up. Filed snapshots are never pruned by retention.

use crate::store::{
    Location, LockedSnapshotStore, Sidecar, SnapshotId, SnapshotStore, StoredSnapshot,
};
use anyhow::bail;
use serde::{Deserialize, Serialize};

/// The maximum length of a trimmed folder name, in Unicode scalar values.
pub const MAX_NAME_CHARS: usize = 64;

/// `folders.json`.
#[derive(Debug, Serialize, Deserialize)]
struct FolderList {
    folders: Vec<String>,
}

impl Sidecar for FolderList {
    const FILE_NAME: &'static str = "folders.json";
    const FORMAT_VERSION: u32 = 1;
}

/// Checks and tidies a folder name: trimmed, 1 to 64 characters, no path
/// separators or control characters, not starting with a dot.
pub fn normalize_name(name: &str) -> anyhow::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a folder name can't be empty");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        bail!("folder names are at most {MAX_NAME_CHARS} characters");
    }
    if name.contains(['/', '\\']) || name.chars().any(char::is_control) || name.starts_with('.') {
        bail!("folder names can't contain slashes or control characters, or start with a dot");
    }
    Ok(name.to_string())
}

/// The folders listed in `folders.json`, in order.
pub(crate) fn read(store: &SnapshotStore<'_>, game_slug: &str) -> anyhow::Result<Vec<String>> {
    Ok(store
        .read_sidecar::<FolderList>(game_slug)?
        .map(|list| list.folders)
        .unwrap_or_default())
}

fn write(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    folders: &[String],
) -> anyhow::Result<()> {
    store.write_sidecar(
        game_slug,
        &FolderList {
            folders: folders.to_vec(),
        },
    )
}

/// Whether two folder names are the same folder: names ignore letter case
/// and surrounding spaces.
pub fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

fn position(folders: &[String], name: &str) -> Option<usize> {
    folders
        .iter()
        .position(|folder| folder.to_lowercase() == name.to_lowercase())
}

/// Every folder of the game: the listed ones in order, then any that only
/// snapshots name, each with its number of snapshots.
pub(crate) fn list(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<Vec<(String, usize)>> {
    Ok(count(
        read(store, game_slug)?,
        &store.list(Some(game_slug), Location::Live)?,
    ))
}

/// The folders `names` (a game's `folders.json`) and any others `live` (the
/// game's live snapshots) are filed in, with their snapshot counts.
pub(crate) fn count(names: Vec<String>, live: &[StoredSnapshot]) -> Vec<(String, usize)> {
    let mut folders = names.into_iter().map(|name| (name, 0)).collect::<Vec<_>>();
    for folder in live
        .iter()
        .filter_map(|entry| entry.summary.folder.as_ref())
    {
        match folders
            .iter_mut()
            .find(|(name, _)| name.to_lowercase() == folder.to_lowercase())
        {
            Some((_, count)) => *count += 1,
            None => folders.push((folder.clone(), 1)),
        }
    }
    folders
}

/// Adds a folder (no-op when it exists, in any letter case) and returns its
/// name as stored.
pub(crate) fn ensure(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    name: &str,
) -> anyhow::Result<String> {
    let name = normalize_name(name)?;
    let mut folders = read(store, game_slug)?;
    if let Some(index) = position(&folders, &name) {
        return Ok(folders[index].clone());
    }
    // A folder only snapshots name keeps its spelling.
    let existing = list(store, game_slug)?
        .into_iter()
        .map(|(name, _)| name)
        .find(|folder| folder.to_lowercase() == name.to_lowercase());
    let name = existing.unwrap_or(name);
    folders.push(name.clone());
    write(store, game_slug, &folders)?;
    Ok(name)
}

/// Files a snapshot in `folder` (created if needed), or unfiles it.
pub(crate) fn move_snapshot(
    store: &LockedSnapshotStore<'_>,
    id: &SnapshotId,
    folder: Option<&str>,
) -> anyhow::Result<crate::types::SnapshotSummary> {
    let game_slug = store.load(id)?.metadata.game_slug;
    let folder = folder
        .map(|name| ensure(store, &game_slug, name))
        .transpose()?;
    Ok(store
        .update_metadata(id, |metadata| metadata.folder = folder)?
        .summary)
}

/// Renames a folder and refiles its snapshots. Renaming onto another
/// existing folder merges the two.
pub(crate) fn rename(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    from: &str,
    to: &str,
) -> anyhow::Result<String> {
    let to = normalize_name(to)?;
    let mut folders = read(store, game_slug)?;
    let live = store.list(Some(game_slug), Location::Live)?;
    let known = count(folders.clone(), &live);
    let Some((from, _)) = known
        .iter()
        .find(|(name, _)| name.to_lowercase() == from.trim().to_lowercase())
    else {
        bail!("{game_slug} has no folder named {from:?}");
    };
    let merging_into = known
        .iter()
        .find(|(name, _)| name.to_lowercase() == to.to_lowercase() && name != from)
        .map(|(name, _)| name.clone());
    let target = merging_into.clone().unwrap_or(to);

    for entry in &live {
        if entry.summary.folder.as_deref() == Some(from.as_str()) {
            store.update_metadata(&entry.id, |metadata| {
                metadata.folder = Some(target.clone());
            })?;
        }
    }
    match (position(&folders, from), merging_into.is_some()) {
        (Some(index), false) => folders[index] = target.clone(),
        (Some(index), true) => {
            folders.remove(index);
        }
        (None, _) => {}
    }
    if position(&folders, &target).is_none() {
        folders.push(target.clone());
    }
    write(store, game_slug, &folders)?;
    Ok(target)
}

/// Removes a folder. Its snapshots stay, unfiled. Returns how many there were.
pub(crate) fn remove(
    store: &LockedSnapshotStore<'_>,
    game_slug: &str,
    name: &str,
) -> anyhow::Result<usize> {
    let mut folders = read(store, game_slug)?;
    let live = store.list(Some(game_slug), Location::Live)?;
    let known = count(folders.clone(), &live);
    let Some((name, _)) = known
        .iter()
        .find(|(folder, _)| folder.to_lowercase() == name.trim().to_lowercase())
    else {
        bail!("{game_slug} has no folder named {name:?}");
    };
    let mut unfiled = 0;
    for entry in &live {
        if entry.summary.folder.as_deref() == Some(name.as_str()) {
            store.update_metadata(&entry.id, |metadata| metadata.folder = None)?;
            unfiled += 1;
        }
    }
    if let Some(index) = position(&folders, name) {
        folders.remove(index);
        write(store, game_slug, &folders)?;
    }
    Ok(unfiled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_and_checked() {
        assert_eq!(normalize_name("  Bosses ").unwrap(), "Bosses");
        assert!(normalize_name("Any% / glitchless").is_err());
        assert!(normalize_name("").is_err());
        assert!(normalize_name(".trash").is_err());
        assert!(normalize_name(&"x".repeat(65)).is_err());
        assert!(normalize_name("Margit, Godrick & co").is_ok());
    }

    #[test]
    fn ensure_is_case_insensitive_and_keeps_order() {
        let root = crate::test_support::temp_dir();
        let root = &LockedSnapshotStore::acquire(&root, std::time::Duration::ZERO).unwrap();
        assert_eq!(ensure(root, "ds3", "Bosses").unwrap(), "Bosses");
        assert_eq!(ensure(root, "ds3", "Any%").unwrap(), "Any%");
        assert_eq!(ensure(root, "ds3", "bosses").unwrap(), "Bosses");
        assert_eq!(read(root, "ds3").unwrap(), ["Bosses", "Any%"]);
        assert!(read(root, "elden-ring").unwrap().is_empty());
    }
}
