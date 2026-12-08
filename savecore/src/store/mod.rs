//! The snapshot store: the single owner of what is in the backup root and
//! how it is laid out.
//!
//! ```text
//! <backup root>/<game>/<name>/           a snapshot (see crate::snapshot)
//! <backup root>/<game>/.trash/<name>/    a snapshot in the trash
//! ```
//!
//! A snapshot's ID, `<game>/<name>`, stays the same in the trash. Rules
//! about the trash, the quick slot, folders and retention live on top of
//! the store, in their own modules.

mod id;

pub(crate) use id::SnapshotId;

use crate::{
    snapshot::{self, LoadedSnapshot, SnapshotFile, SnapshotMetadata},
    types::SnapshotSummary,
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use std::{fs, io};

/// Where the trashed snapshots of a game live, inside the game's directory.
/// The dot keeps it out of live listings and out of snapshot IDs.
pub(crate) const TRASH_DIR: &str = ".trash";

/// Where in the backup root a snapshot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Location {
    Live,
    Trash,
}

/// What show and restore accept: a snapshot in the backup root, or a loose
/// snapshot directory outside it.
#[derive(Debug, Clone)]
pub(crate) enum SnapshotRef {
    Id(SnapshotId),
    Path(Utf8PathBuf),
}

/// A snapshot in the store, as listed.
#[derive(Debug, Clone)]
pub(crate) struct StoredSnapshot {
    pub id: SnapshotId,
    pub summary: SnapshotSummary,
    /// `None` when the metadata is missing or unreadable (see the summary's
    /// warnings).
    pub metadata: Option<SnapshotMetadata>,
}

/// Read access to the backup root.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SnapshotStore<'a> {
    root: &'a Utf8Path,
}

impl<'a> SnapshotStore<'a> {
    pub fn new(root: &'a Utf8Path) -> Self {
        Self { root }
    }

    fn game_dir(&self, game: &str) -> Utf8PathBuf {
        self.root.join(game)
    }

    fn location_dir(&self, game: &str, location: Location) -> Utf8PathBuf {
        match location {
            Location::Live => self.game_dir(game),
            Location::Trash => self.game_dir(game).join(TRASH_DIR),
        }
    }

    /// The directory of `id` in `location` (which may not exist).
    pub fn dir(&self, id: &SnapshotId, location: Location) -> Utf8PathBuf {
        self.location_dir(id.game(), location).join(id.name())
    }

    /// Whether `id` is a snapshot directory in `location`.
    pub fn contains(&self, id: &SnapshotId, location: Location) -> bool {
        self.dir(id, location).is_dir()
    }

    /// The snapshots in `location` of one game or all, newest first.
    /// Incomplete and unreadable snapshots are listed too, with warnings.
    pub fn list(
        &self,
        game: Option<&str>,
        location: Location,
    ) -> anyhow::Result<Vec<StoredSnapshot>> {
        let mut snapshots = Vec::new();
        for game_dir in subdirectories(self.root)? {
            let Some(game_slug) = game_dir.file_name() else {
                continue;
            };
            if game.is_some_and(|slug| slug != game_slug) {
                continue;
            }
            for dir in subdirectories(&self.location_dir(game_slug, location))? {
                let Some(id) = dir
                    .file_name()
                    .and_then(|name| SnapshotId::new(game_slug, name).ok())
                else {
                    continue;
                };
                let entry = self.read(id, &dir);
                if game.is_none_or(|slug| entry.summary.game_slug == slug) {
                    snapshots.push(entry);
                }
            }
        }
        // Names are timestamps, so the ID orders by creation time even for
        // snapshots whose metadata is unreadable.
        snapshots.sort_by(|left, right| right.id.cmp(&left.id));
        Ok(snapshots)
    }

    fn read(&self, id: SnapshotId, dir: &Utf8Path) -> StoredSnapshot {
        let (summary, metadata) = snapshot::summarize(Some(&id), dir);
        StoredSnapshot {
            id,
            summary,
            metadata,
        }
    }

    /// One snapshot in `location`, which may be incomplete.
    pub fn get(&self, id: &SnapshotId, location: Location) -> anyhow::Result<StoredSnapshot> {
        let dir = self.dir(id, location);
        if !dir.is_dir() {
            match location {
                Location::Live => bail!("snapshot not found: {id}"),
                Location::Trash => bail!("{id} is not in the trash"),
            }
        }
        Ok(self.read(id.clone(), &dir))
    }

    /// Loads a live snapshot for restoring; fails unless it is complete.
    pub fn load(&self, id: &SnapshotId) -> anyhow::Result<LoadedSnapshot> {
        let dir = self.dir(id, Location::Live);
        if !dir.is_dir() {
            bail!("snapshot not found: {id}");
        }
        snapshot::load(Some(id), &dir)
    }

    /// Resolves what the user typed: a snapshot ID (looked up in the backup
    /// root first) or a path to a loose snapshot directory, its
    /// `metadata.json` or its `payload.zip`.
    pub fn resolve(&self, reference: &str) -> anyhow::Result<SnapshotRef> {
        if let Ok(id) = SnapshotId::parse(reference)
            && self.contains(&id, Location::Live)
        {
            return Ok(SnapshotRef::Id(id));
        }
        match snapshot::loose_dir(Utf8Path::new(reference)) {
            Some(dir) => Ok(SnapshotRef::Path(dir)),
            None => bail!(
                "snapshot not found: {reference} (not an ID in {} or a snapshot directory)",
                self.root
            ),
        }
    }

    /// The directory and summary of a snapshot in the store or a loose one.
    pub fn summarize(
        &self,
        snapshot: &SnapshotRef,
    ) -> (Utf8PathBuf, SnapshotSummary, Option<SnapshotMetadata>) {
        let (id, dir) = match snapshot {
            SnapshotRef::Id(id) => (Some(id), self.dir(id, Location::Live)),
            SnapshotRef::Path(dir) => (None, dir.clone()),
        };
        let (summary, metadata) = snapshot::summarize(id, &dir);
        (dir, summary, metadata)
    }

    /// Loads a snapshot in the store or a loose one for restoring.
    pub fn load_ref(&self, snapshot: &SnapshotRef) -> anyhow::Result<LoadedSnapshot> {
        match snapshot {
            SnapshotRef::Id(id) => self.load(id),
            SnapshotRef::Path(dir) => snapshot::load(None, dir),
        }
    }

    /// The newest complete live snapshot of `game` whose files are exactly
    /// `files` (same paths, sizes and hashes).
    pub fn find_matching(
        &self,
        game: &str,
        files: &[SnapshotFile],
    ) -> anyhow::Result<Option<SnapshotId>> {
        Ok(self
            .list(Some(game), Location::Live)?
            .into_iter()
            .find(|entry| {
                entry.summary.archive_size.is_some()
                    && entry
                        .metadata
                        .as_ref()
                        .is_some_and(|meta| meta.files == files)
            })
            .map(|entry| entry.id))
    }

    /// Loads a live snapshot's metadata, applies `change` and writes it back.
    pub fn update_metadata(
        &self,
        id: &SnapshotId,
        change: impl FnOnce(&mut SnapshotMetadata),
    ) -> anyhow::Result<StoredSnapshot> {
        let mut loaded = self.load(id)?;
        change(&mut loaded.metadata);
        snapshot::write_metadata(&loaded.dir, &loaded.metadata)?;
        Ok(self.read(id.clone(), &loaded.dir))
    }
}

/// The subdirectories of `dir` whose names don't start with a dot; none if
/// `dir` doesn't exist.
fn subdirectories(dir: &Utf8Path) -> anyhow::Result<Vec<Utf8PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("failed to read {dir}")),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if let Ok(path) = Utf8PathBuf::from_path_buf(entry.path()) {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(id: &str) -> SnapshotId {
        SnapshotId::parse(id).unwrap()
    }

    #[test]
    fn ids_are_relative_to_the_backup_root() {
        let root = crate::test_support::temp_dir();
        fs::create_dir_all(root.join("ds3/20000101T000000.000Z")).unwrap();
        let store = SnapshotStore::new(&root);

        let listed = store.list(None, Location::Live).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id("ds3/20000101T000000.000Z"));
        assert_eq!(listed[0].summary.id, "ds3/20000101T000000.000Z");
        assert_eq!(
            store.dir(&listed[0].id, Location::Live),
            root.join("ds3/20000101T000000.000Z")
        );
        assert_eq!(
            store.dir(&listed[0].id, Location::Trash),
            root.join("ds3/.trash/20000101T000000.000Z")
        );
    }

    #[test]
    fn ids_are_resolved_in_the_backup_root_before_the_working_directory() {
        let root = crate::test_support::temp_dir();
        let dir = root.join("ds3/snap");
        fs::create_dir_all(&dir).unwrap();
        let store = SnapshotStore::new(&root);

        assert!(matches!(
            store.resolve("ds3/snap").unwrap(),
            SnapshotRef::Id(found) if found == id("ds3/snap")
        ));
        assert!(matches!(
            store.resolve(dir.as_str()).unwrap(),
            SnapshotRef::Path(found) if found == dir
        ));
        assert!(store.resolve(dir.join("metadata.json").as_str()).is_err());
        assert!(
            store
                .resolve("ds3/missing")
                .unwrap_err()
                .to_string()
                .contains("snapshot not found")
        );
        assert!(store.get(&id("ds3/missing"), Location::Live).is_err());
    }
}
