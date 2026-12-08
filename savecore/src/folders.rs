//! Folders: one level of named groups per game for organizing snapshots
//! (say "Bosses" or "Any%").
//!
//! A snapshot's folder is stored in its own metadata (`folder`), so moving
//! a snapshot never moves files. The game's folder list lives in
//! `<backup root>/<game>/folders.json`, which keeps empty folders and their
//! order; a folder a snapshot names that is missing from the list still
//! shows up. Filed snapshots are never pruned by retention.

use crate::snapshot;
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use std::{fs, io};

pub const FOLDERS_FILE: &str = "folders.json";
const FORMAT_VERSION: u32 = 1;
const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Serialize, Deserialize)]
struct FolderList {
    format_version: u32,
    folders: Vec<String>,
}

fn list_path(backup_root: &Utf8Path, game_slug: &str) -> Utf8PathBuf {
    backup_root.join(game_slug).join(FOLDERS_FILE)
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
pub(crate) fn read(backup_root: &Utf8Path, game_slug: &str) -> anyhow::Result<Vec<String>> {
    let path = list_path(backup_root, game_slug);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("failed to read {path}")),
    };
    let list: FolderList =
        serde_json::from_slice(&bytes).with_context(|| format!("{path} is unreadable"))?;
    if list.format_version != FORMAT_VERSION {
        bail!("{path} was written by an incompatible version");
    }
    Ok(list.folders)
}

fn write(backup_root: &Utf8Path, game_slug: &str, folders: &[String]) -> anyhow::Result<()> {
    let path = list_path(backup_root, game_slug);
    let dir = backup_root.join(game_slug);
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {dir}"))?;
    let partial = path.with_extension("json.partial");
    let list = FolderList {
        format_version: FORMAT_VERSION,
        folders: folders.to_vec(),
    };
    fs::write(&partial, serde_json::to_vec_pretty(&list)?)
        .with_context(|| format!("failed to write {partial}"))?;
    fs::rename(&partial, &path).with_context(|| format!("failed to move {partial} into place"))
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
    backup_root: &Utf8Path,
    game_slug: &str,
) -> anyhow::Result<Vec<(String, usize)>> {
    let mut folders = read(backup_root, game_slug)?
        .into_iter()
        .map(|name| (name, 0))
        .collect::<Vec<_>>();
    for summary in snapshot::list(backup_root, Some(game_slug))? {
        let Some(folder) = summary.folder else {
            continue;
        };
        match folders
            .iter_mut()
            .find(|(name, _)| name.to_lowercase() == folder.to_lowercase())
        {
            Some((_, count)) => *count += 1,
            None => folders.push((folder, 1)),
        }
    }
    Ok(folders)
}

/// Adds a folder (no-op when it exists, in any letter case) and returns its
/// name as stored.
pub(crate) fn ensure(
    backup_root: &Utf8Path,
    game_slug: &str,
    name: &str,
) -> anyhow::Result<String> {
    let name = normalize_name(name)?;
    let mut folders = read(backup_root, game_slug)?;
    if let Some(index) = position(&folders, &name) {
        return Ok(folders[index].clone());
    }
    // A folder only snapshots name keeps its spelling.
    let existing = list(backup_root, game_slug)?
        .into_iter()
        .map(|(name, _)| name)
        .find(|folder| folder.to_lowercase() == name.to_lowercase());
    let name = existing.unwrap_or(name);
    folders.push(name.clone());
    write(backup_root, game_slug, &folders)?;
    Ok(name)
}

/// Files a snapshot in `folder` (created if needed), or unfiles it.
pub(crate) fn move_snapshot(
    backup_root: &Utf8Path,
    reference: &str,
    folder: Option<&str>,
) -> anyhow::Result<crate::types::SnapshotSummary> {
    let game_slug = snapshot::load(backup_root, reference)?.metadata.game_slug;
    let folder = folder
        .map(|name| ensure(backup_root, &game_slug, name))
        .transpose()?;
    Ok(snapshot::update_metadata(backup_root, reference, |metadata| metadata.folder = folder)?.0)
}

/// Renames a folder and refiles its snapshots. Renaming onto another
/// existing folder merges the two.
pub(crate) fn rename(
    backup_root: &Utf8Path,
    game_slug: &str,
    from: &str,
    to: &str,
) -> anyhow::Result<String> {
    let to = normalize_name(to)?;
    let mut folders = read(backup_root, game_slug)?;
    let known = list(backup_root, game_slug)?;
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

    for summary in snapshot::list(backup_root, Some(game_slug))? {
        if summary.folder.as_deref() == Some(from.as_str()) {
            snapshot::update_metadata(backup_root, &summary.id, |metadata| {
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
    write(backup_root, game_slug, &folders)?;
    Ok(target)
}

/// Removes a folder. Its snapshots stay, unfiled. Returns how many there were.
pub(crate) fn remove(backup_root: &Utf8Path, game_slug: &str, name: &str) -> anyhow::Result<usize> {
    let mut folders = read(backup_root, game_slug)?;
    let known = list(backup_root, game_slug)?;
    let Some((name, _)) = known
        .iter()
        .find(|(folder, _)| folder.to_lowercase() == name.trim().to_lowercase())
    else {
        bail!("{game_slug} has no folder named {name:?}");
    };
    let mut unfiled = 0;
    for summary in snapshot::list(backup_root, Some(game_slug))? {
        if summary.folder.as_deref() == Some(name.as_str()) {
            snapshot::update_metadata(backup_root, &summary.id, |metadata| metadata.folder = None)?;
            unfiled += 1;
        }
    }
    if let Some(index) = position(&folders, name) {
        folders.remove(index);
        write(backup_root, game_slug, &folders)?;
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
        assert_eq!(ensure(&root, "ds3", "Bosses").unwrap(), "Bosses");
        assert_eq!(ensure(&root, "ds3", "Any%").unwrap(), "Any%");
        assert_eq!(ensure(&root, "ds3", "bosses").unwrap(), "Bosses");
        assert_eq!(read(&root, "ds3").unwrap(), ["Bosses", "Any%"]);
        assert!(read(&root, "elden-ring").unwrap().is_empty());
    }
}
