//! The trash: deleted snapshots wait here before they are gone for good.
//!
//! Deleting moves the snapshot directory to
//! `<backup root>/<game>/.trash/<name>/` (the dot keeps it out of snapshot
//! listings) and records when in `trashed.json`. A trashed snapshot keeps its
//! ID, `<game>/<name>`, and restoring moves it back unchanged. Trash older
//! than `[retention] trash_days` is emptied whenever snapshots are written
//! or pruned.

use crate::{
    quick, snapshot,
    types::{SnapshotSummary, TrashEntry},
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{fs, io};

pub const TRASH_DIR: &str = ".trash";
const TRASHED_FILE: &str = "trashed.json";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct Trashed {
    format_version: u32,
    /// RFC 3339, UTC.
    trashed_at: String,
}

fn trash_dir(backup_root: &Utf8Path, game_slug: &str) -> Utf8PathBuf {
    backup_root.join(game_slug).join(TRASH_DIR)
}

/// Splits `<game>/<name>`, refusing anything that could leave the game's
/// directory.
fn split_id(id: &str) -> anyhow::Result<(&str, &str)> {
    match id.split_once('/') {
        Some((game, name))
            if !game.is_empty()
                && !name.is_empty()
                && !game.starts_with('.')
                && !name.starts_with('.')
                && !name.contains(['/', '\\'])
                && !game.contains('\\') =>
        {
            Ok((game, name))
        }
        _ => bail!("{id} is not a snapshot ID (<game>/<timestamp>)"),
    }
}

/// Moves a snapshot in the backup root to its game's trash. If it was the
/// quickload slot, quickload falls back to the newest quicksave.
pub(crate) fn move_to_trash(
    backup_root: &Utf8Path,
    reference: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<SnapshotSummary> {
    let dir = snapshot::resolve_reference(backup_root, reference)?;
    let (summary, _) = snapshot::summarize(backup_root, &dir);
    let Ok((game_slug, name)) = split_id(&summary.id) else {
        bail!("{reference} isn't in the backup root, so it can't go to the trash");
    };
    let trash = trash_dir(backup_root, game_slug);
    fs::create_dir_all(&trash).with_context(|| format!("failed to create {trash}"))?;
    let target = trash.join(name);
    if target.exists() {
        bail!("the trash already holds a snapshot named {name}");
    }
    fs::write(
        dir.join(TRASHED_FILE),
        serde_json::to_vec_pretty(&Trashed {
            format_version: FORMAT_VERSION,
            trashed_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        })?,
    )
    .with_context(|| format!("failed to mark {dir} as trashed"))?;
    fs::rename(&dir, &target)
        .with_context(|| format!("failed to move {} to the trash", summary.id))?;
    quick::clear_if_current(backup_root, game_slug, &summary.id)?;
    Ok(summary)
}

/// The trashed snapshots of one game or all, most recently trashed first.
pub(crate) fn list(
    backup_root: &Utf8Path,
    game_slug: Option<&str>,
    trash_days: u32,
) -> anyhow::Result<Vec<TrashEntry>> {
    let mut entries = Vec::new();
    for game_dir in subdirectories(backup_root, false)? {
        let Some(game) = game_dir.file_name() else {
            continue;
        };
        if game_slug.is_some_and(|slug| slug != game) {
            continue;
        }
        for dir in subdirectories(&game_dir.join(TRASH_DIR), true)? {
            let Some(name) = dir.file_name() else {
                continue;
            };
            let (mut summary, _) = snapshot::summarize(backup_root, &dir);
            summary.id = format!("{game}/{name}");
            let trashed_at = read_trashed(&dir);
            let expires_at = trashed_at
                .filter(|_| trash_days > 0)
                .map(|at| at + Duration::days(i64::from(trash_days)));
            entries.push(TrashEntry {
                summary,
                trashed_at: trashed_at.map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true)),
                expires_at: expires_at.map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true)),
            });
        }
    }
    entries.sort_by(|left, right| {
        right
            .trashed_at
            .cmp(&left.trashed_at)
            .then_with(|| right.summary.id.cmp(&left.summary.id))
    });
    Ok(entries)
}

fn read_trashed(dir: &Utf8Path) -> Option<DateTime<Utc>> {
    let bytes = fs::read(dir.join(TRASHED_FILE)).ok()?;
    let trashed: Trashed = serde_json::from_slice(&bytes).ok()?;
    DateTime::parse_from_rfc3339(&trashed.trashed_at)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// Moves a trashed snapshot back where it was.
pub(crate) fn restore(backup_root: &Utf8Path, id: &str) -> anyhow::Result<SnapshotSummary> {
    let (game_slug, name) = split_id(id)?;
    let source = trash_dir(backup_root, game_slug).join(name);
    if !source.is_dir() {
        bail!("{id} is not in the trash");
    }
    let target = backup_root.join(game_slug).join(name);
    if target.exists() {
        bail!("{id} already exists outside the trash");
    }
    fs::rename(&source, &target)
        .with_context(|| format!("failed to restore {id} from the trash"))?;
    let _ = fs::remove_file(target.join(TRASHED_FILE));
    Ok(snapshot::summarize(backup_root, &target).0)
}

/// Permanently deletes trashed snapshots: the given IDs, or everything in
/// the trash of one game or all. Returns the IDs deleted, most recently
/// trashed first; a dry run returns them without deleting anything.
pub(crate) fn delete_forever(
    backup_root: &Utf8Path,
    game_slug: Option<&str>,
    ids: Option<&[String]>,
    dry_run: bool,
) -> anyhow::Result<Vec<String>> {
    let selected = list(backup_root, game_slug, 0)?
        .into_iter()
        .map(|entry| entry.summary.id)
        .filter(|id| ids.is_none_or(|ids| ids.contains(id)))
        .collect::<Vec<_>>();
    if let Some(ids) = ids
        && let Some(missing) = ids.iter().find(|id| !selected.contains(id))
    {
        bail!("{missing} is not in the trash");
    }
    if !dry_run {
        for id in &selected {
            remove_trashed(backup_root, id)?;
        }
    }
    Ok(selected)
}

/// Deletes trash older than `trash_days` (0 keeps it forever). Entries
/// without a readable trash date are kept.
pub(crate) fn purge_expired(
    backup_root: &Utf8Path,
    game_slug: Option<&str>,
    trash_days: u32,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<String>> {
    if trash_days == 0 {
        return Ok(Vec::new());
    }
    let mut purged = Vec::new();
    for entry in list(backup_root, game_slug, trash_days)? {
        let expired = entry
            .expires_at
            .as_deref()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at <= now);
        if expired {
            remove_trashed(backup_root, &entry.summary.id)?;
            purged.push(entry.summary.id);
        }
    }
    Ok(purged)
}

fn remove_trashed(backup_root: &Utf8Path, id: &str) -> anyhow::Result<()> {
    let (game_slug, name) = split_id(id)?;
    let dir = trash_dir(backup_root, game_slug).join(name);
    fs::remove_dir_all(&dir).with_context(|| format!("failed to delete {id} from the trash"))
}

fn subdirectories(dir: &Utf8Path, include_dot: bool) -> anyhow::Result<Vec<Utf8PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("failed to read {dir}")),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || (!include_dot && entry.file_name().to_string_lossy().starts_with('.'))
        {
            continue;
        }
        if let Ok(path) = Utf8PathBuf::from_path_buf(entry.path()) {
            dirs.push(path);
        }
    }
    Ok(dirs)
}
