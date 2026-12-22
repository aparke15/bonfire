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
pub(crate) mod sidecar;

pub(crate) use id::SnapshotId;
pub(crate) use sidecar::Sidecar;

use crate::{
    snapshot::{self, LoadedSnapshot, SnapshotFile, SnapshotMetadata},
    stable::FileContents,
    types::SnapshotSummary,
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io,
    ops::Deref,
    thread,
    time::{Duration, Instant},
};

/// How many snapshots of one game can be created in the same millisecond.
const MAX_SAME_MILLISECOND: u32 = 100;

/// The backup-root lock file (see [`LockedSnapshotStore`]).
const LOCK_FILE: &str = ".lock";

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
    /// When a snapshot in the trash was put there, if that is readable.
    pub trashed_at: Option<DateTime<Utc>>,
}

/// `trashed.json`, inside a snapshot in the trash.
#[derive(Debug, Serialize, Deserialize)]
struct Trashed {
    /// RFC 3339, UTC.
    trashed_at: String,
}

impl Sidecar for Trashed {
    const FILE_NAME: &'static str = "trashed.json";
    const FORMAT_VERSION: u32 = 1;
}

impl Trashed {
    /// When the snapshot in `dir` was trashed; `None` when it wasn't or the
    /// record is unreadable.
    fn read(dir: &Utf8Path) -> Option<DateTime<Utc>> {
        let trashed = sidecar::read::<Self>(&dir.join(Self::FILE_NAME)).ok()??;
        DateTime::parse_from_rfc3339(&trashed.trashed_at)
            .ok()
            .map(|at| at.with_timezone(&Utc))
    }
}

/// Read access to the backup root. Writes go through
/// [`LockedSnapshotStore`].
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
                let entry = self.read(id, &dir, location);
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

    fn read(&self, id: SnapshotId, dir: &Utf8Path, location: Location) -> StoredSnapshot {
        let (summary, metadata) = snapshot::summarize(Some(&id), dir);
        StoredSnapshot {
            id,
            summary,
            metadata,
            trashed_at: match location {
                Location::Live => None,
                Location::Trash => Trashed::read(dir),
            },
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
        Ok(self.read(id.clone(), &dir, location))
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

    /// The ID [`Self::create`] would give a snapshot of `game` made at `now`,
    /// without creating anything. It ignores clashes within the same
    /// millisecond.
    pub fn preview_id(&self, game: &str, now: DateTime<Utc>) -> anyhow::Result<SnapshotId> {
        SnapshotId::new(game, &name_for(now, 0))
    }

    fn sidecar_path<S: Sidecar>(&self, game: &str) -> Utf8PathBuf {
        self.game_dir(game).join(S::FILE_NAME)
    }

    /// Reads the game's sidecar `S`; `None` if it has none.
    pub fn read_sidecar<S: Sidecar>(&self, game: &str) -> anyhow::Result<Option<S>> {
        sidecar::read(&self.sidecar_path::<S>(game))
    }
}

/// The backup-root lock, held for the duration of anything that writes
/// snapshots or save files, so the desktop app, the CLI and auto-backup
/// never interleave writes. It is the only way to write to the store, and
/// reads through it like a [`SnapshotStore`].
///
/// The lock is an OS file lock on `<backup root>/.lock`; it is released
/// when the guard drops or the process exits, so a crash can't leave it
/// stuck.
#[derive(Debug)]
pub(crate) struct LockedSnapshotStore<'a> {
    store: SnapshotStore<'a>,
    _lock: File,
}

impl<'a> Deref for LockedSnapshotStore<'a> {
    type Target = SnapshotStore<'a>;

    fn deref(&self) -> &SnapshotStore<'a> {
        &self.store
    }
}

impl<'a> LockedSnapshotStore<'a> {
    /// Locks the backup root at `root`, creating it if needed. Waits up to
    /// `timeout` for another process to finish.
    pub fn acquire(root: &'a Utf8Path, timeout: Duration) -> anyhow::Result<Self> {
        fs::create_dir_all(root).with_context(|| format!("failed to create backup root {root}"))?;
        let path = root.join(LOCK_FILE);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("failed to open {path}"))?;
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Self {
                        store: SnapshotStore::new(root),
                        _lock: file,
                    });
                }
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(TryLockError::WouldBlock) => bail!(
                    "another Bonfire process is writing to {root}; try again once it finishes"
                ),
                Err(TryLockError::Error(error)) => {
                    return Err(error).with_context(|| format!("failed to lock {path}"));
                }
            }
        }
    }

    /// Creates a snapshot of `game` made at `now`, with a new ID: the
    /// payload is written from `contents`, then `metadata` (with the
    /// payload's checksum filled in) last.
    pub fn create(
        &self,
        game: &str,
        now: DateTime<Utc>,
        contents: &FileContents,
        metadata: SnapshotMetadata,
    ) -> anyhow::Result<(SnapshotId, Utf8PathBuf, SnapshotMetadata)> {
        let (id, dir) = self.reserve(game, now)?;
        let metadata = snapshot::write(&dir, contents, metadata)?;
        Ok((id, dir, metadata))
    }

    /// Creates the empty directory of a new snapshot. Its name is `now` as a
    /// zero-padded timestamp, with a `-NN` suffix when another snapshot of
    /// the game, live or in the trash, already has that name. That keeps
    /// IDs unique and in creation order.
    fn reserve(&self, game: &str, now: DateTime<Utc>) -> anyhow::Result<(SnapshotId, Utf8PathBuf)> {
        let game_dir = self.game_dir(game);
        fs::create_dir_all(&game_dir).with_context(|| format!("failed to create {game_dir}"))?;
        for attempt in 0..MAX_SAME_MILLISECOND {
            let id = SnapshotId::new(game, &name_for(now, attempt))?;
            if self.contains(&id, Location::Trash) {
                continue;
            }
            let dir = self.dir(&id, Location::Live);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok((id, dir)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).with_context(|| format!("failed to create {dir}")),
            }
        }
        bail!("could not find a free snapshot name under {game_dir}")
    }

    /// Replaces the game's sidecar `S` atomically.
    pub fn write_sidecar<S: Sidecar>(&self, game: &str, value: &S) -> anyhow::Result<()> {
        let game_dir = self.game_dir(game);
        fs::create_dir_all(&game_dir).with_context(|| format!("failed to create {game_dir}"))?;
        sidecar::write(&self.sidecar_path::<S>(game), value)
    }

    /// Removes the game's sidecar `S`, if it has one.
    pub fn remove_sidecar<S: Sidecar>(&self, game: &str) -> anyhow::Result<()> {
        sidecar::remove(&self.sidecar_path::<S>(game))
    }

    /// Moves a live snapshot to the trash, recording `now` as when. Returns
    /// its summary from before the move.
    pub fn trash(&self, id: &SnapshotId, now: DateTime<Utc>) -> anyhow::Result<SnapshotSummary> {
        let summary = self.get(id, Location::Live)?.summary;
        let source = self.dir(id, Location::Live);
        let target = self.dir(id, Location::Trash);
        // Unreachable while the store picks the names, but a hand-made
        // directory could clash.
        if target.exists() {
            bail!("the trash already holds a snapshot named {}", id.name());
        }
        let trash = self.location_dir(id.game(), Location::Trash);
        fs::create_dir_all(&trash).with_context(|| format!("failed to create {trash}"))?;
        sidecar::write(
            &source.join(Trashed::FILE_NAME),
            &Trashed {
                trashed_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            },
        )
        .with_context(|| format!("failed to mark {id} as trashed"))?;
        fs::rename(&source, &target)
            .with_context(|| format!("failed to move {id} to the trash"))?;
        Ok(summary)
    }

    /// Moves a snapshot from the trash back to the live location, unchanged.
    pub fn untrash(&self, id: &SnapshotId) -> anyhow::Result<SnapshotSummary> {
        self.get(id, Location::Trash)?;
        let source = self.dir(id, Location::Trash);
        let target = self.dir(id, Location::Live);
        if target.exists() {
            bail!("{id} already exists outside the trash");
        }
        fs::rename(&source, &target)
            .with_context(|| format!("failed to restore {id} from the trash"))?;
        sidecar::remove(&target.join(Trashed::FILE_NAME))?;
        Ok(self.read(id.clone(), &target, Location::Live).summary)
    }

    /// Deletes a snapshot in `location` for good.
    pub fn remove_permanently(&self, id: &SnapshotId, location: Location) -> anyhow::Result<()> {
        let dir = self.dir(id, location);
        // A snapshot ID can only name `<root>/<game>[/.trash]/<name>`; still,
        // check that it is a real directory before a recursive delete.
        let is_dir = fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir());
        if !is_dir {
            bail!(
                "refusing to delete {dir}: not a snapshot directory of {}",
                id.game()
            );
        }
        fs::remove_dir_all(&dir).with_context(|| match location {
            Location::Live => format!("failed to delete snapshot {id}"),
            Location::Trash => format!("failed to delete {id} from the trash"),
        })
    }

    /// Loads a live snapshot's metadata, applies `change` and writes it back.
    pub fn update_metadata(
        &self,
        id: &SnapshotId,
        change: impl FnOnce(&mut SnapshotMetadata),
    ) -> anyhow::Result<StoredSnapshot> {
        self.update_metadata_in(id, Location::Live, change)
    }

    /// Loads a snapshot's metadata in `location`, applies `change` and writes
    /// it back.
    pub fn update_metadata_in(
        &self,
        id: &SnapshotId,
        location: Location,
        change: impl FnOnce(&mut SnapshotMetadata),
    ) -> anyhow::Result<StoredSnapshot> {
        let dir = self.dir(id, location);
        if !dir.is_dir() {
            match location {
                Location::Live => bail!("snapshot not found: {id}"),
                Location::Trash => bail!("{id} is not in the trash"),
            }
        }
        let mut loaded = snapshot::load(Some(id), &dir)?;
        change(&mut loaded.metadata);
        snapshot::write_metadata(&loaded.dir, &loaded.metadata)?;
        Ok(self.read(id.clone(), &loaded.dir, location))
    }
}

/// The newest complete snapshot in `live` (a game's live snapshots, as
/// [`SnapshotStore::list`] gives them) whose files are exactly `files` (same
/// paths, sizes and hashes).
pub(crate) fn find_matching<'a>(
    live: &'a [StoredSnapshot],
    files: &[SnapshotFile],
) -> Option<&'a SnapshotId> {
    live.iter()
        .find(|entry| {
            entry.summary.archive_size.is_some()
                && entry
                    .metadata
                    .as_ref()
                    .is_some_and(|meta| meta.files == files)
        })
        .map(|entry| &entry.id)
}

/// Adds the snapshot `entry` to `live` (a listing, as
/// [`SnapshotStore::list`] gives it), keeping it newest first.
pub(crate) fn insert_listed(live: &mut Vec<StoredSnapshot>, entry: StoredSnapshot) {
    let at = live.partition_point(|listed| listed.id > entry.id);
    live.insert(at, entry);
}

/// A snapshot name: `now` as a zero-padded timestamp, plus `-NN` for the
/// `attempt`th clash. Zero-padding makes string order creation order.
fn name_for(now: DateTime<Utc>, attempt: u32) -> String {
    let base = now.format("%Y%m%dT%H%M%S%.3fZ");
    if attempt == 0 {
        base.to_string()
    } else {
        format!("{base}-{attempt:02}")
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

    fn metadata(game: &str) -> SnapshotMetadata {
        SnapshotMetadata {
            format_version: snapshot::FORMAT_VERSION,
            game_slug: game.into(),
            game_name: game.into(),
            created_at: "2000-01-01T00:00:00.000Z".into(),
            kind: snapshot::SnapshotKind::Manual,
            label: None,
            notes: None,
            folder: None,
            location: None,
            location_source: None,
            attempts: 0,
            steam_id64: None,
            source_path: "/saves".into(),
            files: Vec::new(),
            play_times: Default::default(),
            archive_sha256: String::new(),
            app_version: "test".into(),
        }
    }

    fn lock(root: &Utf8Path) -> LockedSnapshotStore<'_> {
        LockedSnapshotStore::acquire(root, Duration::ZERO).unwrap()
    }

    fn create(store: &LockedSnapshotStore<'_>, now: DateTime<Utc>) -> SnapshotId {
        let contents = vec![("DS30000.sl2".to_string(), b"save".to_vec())];
        store
            .create("ds3", now, &contents, metadata("ds3"))
            .unwrap()
            .0
    }

    #[test]
    fn ids_are_unique_and_in_creation_order_within_a_millisecond() {
        let root = crate::test_support::temp_dir();
        let store = lock(&root);
        let start = Utc::now();
        // Past the tenth same-millisecond snapshot, and across seconds.
        let mut ids = (0..12).map(|_| create(&store, start)).collect::<Vec<_>>();
        assert!(ids[1].name().ends_with("-01"));
        ids.push(create(&store, start + chrono::Duration::milliseconds(1)));
        ids.push(create(&store, start + chrono::Duration::seconds(10)));

        // Strictly increasing, so also unique.
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
        let listed = store.list(Some("ds3"), Location::Live).unwrap();
        assert_eq!(
            listed.into_iter().map(|entry| entry.id).collect::<Vec<_>>(),
            ids.into_iter().rev().collect::<Vec<_>>()
        );
    }

    #[test]
    fn preview_id_agrees_with_create() {
        let root = crate::test_support::temp_dir();
        let store = lock(&root);
        let now = Utc::now();
        let preview = store.preview_id("ds3", now).unwrap();
        assert!(!root.join("ds3").exists(), "preview creates nothing");
        assert_eq!(create(&store, now), preview);
    }

    #[test]
    fn a_listing_with_new_snapshots_added_is_the_listing_of_the_store() {
        let root = crate::test_support::temp_dir();
        let store = lock(&root);
        let start = Utc::now();
        create(&store, start);
        create(&store, start + chrono::Duration::seconds(20));
        let mut live = store.list(Some("ds3"), Location::Live).unwrap();
        // Newer, older, between and in the same millisecond as the others.
        for seconds in [30, -10, 10, 20] {
            let id = create(&store, start + chrono::Duration::seconds(seconds));
            insert_listed(&mut live, store.get(&id, Location::Live).unwrap());
        }
        let ids = |listing: &[StoredSnapshot]| {
            listing
                .iter()
                .map(|entry| entry.summary.id.clone())
                .collect::<Vec<_>>()
        };
        let fresh = store.list(Some("ds3"), Location::Live).unwrap();
        assert_eq!(ids(&live), ids(&fresh));
        assert_eq!(live.len(), 6);
        assert_eq!(find_matching(&live, &[]), Some(&fresh[0].id));
    }

    #[test]
    fn ids_are_unique_across_live_and_trash() {
        let root = crate::test_support::temp_dir();
        let store = lock(&root);
        let now = Utc::now();
        let first = create(&store, now);
        store.trash(&first, now).unwrap();

        let second = create(&store, now);
        assert_ne!(second, first);
        assert!(second.name().ends_with("-01"));
        // So untrashing can't clash.
        store.untrash(&first).unwrap();
        assert!(store.contains(&first, Location::Live));
        assert!(store.contains(&second, Location::Live));
    }

    #[test]
    fn trashed_snapshots_keep_their_id_and_record_when() {
        let root = crate::test_support::temp_dir();
        let store = lock(&root);
        let now = Utc::now();
        let id = create(&store, now);
        store.trash(&id, now).unwrap();

        assert!(store.list(None, Location::Live).unwrap().is_empty());
        let trashed = store.list(None, Location::Trash).unwrap();
        assert_eq!(trashed.len(), 1);
        assert_eq!(trashed[0].id, id);
        assert_eq!(trashed[0].summary.id, id.to_string());
        assert_eq!(
            trashed[0].trashed_at.map(|at| at.timestamp_millis()),
            Some(now.timestamp_millis())
        );
        assert!(store.load(&id).is_err());

        let restored = store.untrash(&id).unwrap();
        assert_eq!(restored.id, id.to_string());
        assert!(store.list(None, Location::Trash).unwrap().is_empty());
        assert!(
            !store
                .dir(&id, Location::Live)
                .join(Trashed::FILE_NAME)
                .exists()
        );
        store.load(&id).unwrap();

        store.remove_permanently(&id, Location::Live).unwrap();
        assert!(store.list(None, Location::Live).unwrap().is_empty());
        assert!(store.remove_permanently(&id, Location::Live).is_err());
    }

    #[test]
    fn a_second_lock_holder_times_out_until_the_first_is_dropped() {
        let root = crate::test_support::temp_dir();
        let first = lock(&root);

        let err = LockedSnapshotStore::acquire(&root, Duration::from_millis(100)).unwrap_err();
        assert!(err.to_string().contains("another Bonfire process"));

        drop(first);
        lock(&root);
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
