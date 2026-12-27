//! Taking a snapshot of a game's save, in two steps that can't be called in
//! the wrong order:
//!
//! 1. [`read_save`] picks the save directory ([`Source`]) and reads its save
//!    files in a stable state, giving a [`SaveReading`].
//! 2. The reading is finished one of three ways: [`SaveReading::take`]
//!    writes it into the snapshot store (and needs the backup-root lock),
//!    [`SaveReading::write_loose`] writes a loose snapshot (`--out`), and
//!    [`SaveReading::preview`] / [`SaveReading::preview_loose`] report a dry
//!    run without writing anything.
//!
//! `take` decides by the snapshot's kind whether an identical snapshot
//! makes the write unnecessary, and does what follows every write: setting
//! the quick slot for a quicksave, applying retention to the kind, and
//! purging expired trash.

use crate::{
    SaveFormat, archive,
    context::{Context, Game},
    detect, folders, locations, process, quick, resolve,
    retention::{self, Spared},
    snapshot::{
        self, FORMAT_VERSION, LocationSource, PAYLOAD_FILE, SnapshotFile, SnapshotKind,
        SnapshotMetadata,
    },
    stable::{self, StableFiles},
    store::{self, Location, LockedSnapshotStore, SnapshotId, SnapshotStore, StoredSnapshot},
    trash,
    types::{ActivityWarning, BackupResult, ResolvedSaveCandidate},
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, SecondsFormat, Utc};
use std::fs;

/// Which save directory to read.
pub(crate) enum Source {
    /// The existing candidate with the most save files, optionally for one
    /// Steam account.
    Resolve { steam_id64: Option<String> },
    /// The save a restore is about to overwrite (one of the candidates),
    /// with the game-activity warnings of the restore's plan, which has
    /// just read the process table.
    Target(
        ResolvedSaveCandidate,
        Vec<ResolvedSaveCandidate>,
        Vec<ActivityWarning>,
    ),
}

/// What the player chose to attach to a snapshot.
#[derive(Debug, Clone, Default)]
pub(crate) struct Details {
    pub label: Option<String>,
    pub notes: Option<String>,
    /// File the snapshot in this folder (created if needed).
    pub folder: Option<String>,
    /// Optional free-text in-game location. Without one, the snapshot gets
    /// the location detected from the save, if any.
    pub location: Option<String>,
}

/// How [`SaveReading::take`] ended.
#[derive(Debug)]
// Short-lived: callers unpack it straight away.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Taken {
    /// A new snapshot was written; `pruned` are the snapshots of its kind
    /// retention removed afterwards.
    Created {
        backup: BackupResult,
        pruned: Vec<String>,
    },
    /// An identical snapshot of the game already exists, so nothing was
    /// written (auto-backups and safety snapshots only).
    Unchanged { matches: SnapshotId },
}

/// A game's save files, read in a stable state and ready to be snapshotted.
pub(crate) struct SaveReading<'a> {
    ctx: &'a Context,
    game: Game<'a>,
    source: ResolvedSaveCandidate,
    candidates: Vec<ResolvedSaveCandidate>,
    current: StableFiles,
    activity_warnings: Vec<ActivityWarning>,
    /// See [`Self::sparing`].
    in_use: Option<String>,
}

/// Resolves `source` and reads its save files in a stable state (see
/// [`crate::stable`]). Fails when there are none. Also collects the
/// game-activity warnings, which every result reports ([`Source::Target`]
/// brings its own).
pub(crate) fn read_save<'a>(
    ctx: &'a Context,
    game: Game<'a>,
    source: Source,
) -> anyhow::Result<SaveReading<'a>> {
    let (source, candidates, activity_warnings) = match source {
        Source::Resolve { steam_id64 } => {
            let (source, candidates) = resolve_source(ctx, &game, steam_id64.as_deref())?;
            (source, candidates, None)
        }
        Source::Target(target, candidates, warnings) => (target, candidates, Some(warnings)),
    };
    let patterns = &game.manifest.patterns;
    let dir = Utf8Path::new(&source.path);
    let current = stable::read_save_files(dir, patterns, ctx.stable_read())?;
    if current.files.is_empty() {
        bail!("no save files matching {} in {dir}", patterns.join(", "));
    }
    let activity_warnings = match activity_warnings {
        Some(warnings) => warnings,
        None => process::activity_warnings(game.manifest, ctx.processes())?,
    };
    Ok(SaveReading {
        ctx,
        game,
        source,
        candidates,
        current,
        activity_warnings,
        in_use: None,
    })
}

/// Picks the save directory to back up from: the existing candidate with
/// the most save files, for the configured Steam account when `steam_id64`
/// names none. Returns it and all candidates.
pub(crate) fn resolve_source(
    ctx: &Context,
    game: &Game<'_>,
    steam_id64: Option<&str>,
) -> anyhow::Result<(ResolvedSaveCandidate, Vec<ResolvedSaveCandidate>)> {
    let manifest = game.manifest;
    if !game.installed() {
        bail!(
            "'{}' (Steam app {}) is not installed in any detected Steam library",
            manifest.name,
            manifest.steam_appid().unwrap_or_default()
        );
    }
    let steam_id64 = ctx.steam_id64_for(&manifest.slug, steam_id64);
    let candidates = resolve::resolve_save_candidates(
        manifest,
        game.steam_app,
        steam_id64.as_deref(),
        ctx.environment(),
    )?;
    let Some(selected) = resolve::select_best_candidate(&candidates) else {
        let attempted = candidates
            .iter()
            .map(|candidate| candidate.path.as_str())
            .collect::<Vec<_>>();
        bail!(
            "no save directory found for '{}'; looked in: {}",
            manifest.slug,
            if attempted.is_empty() {
                "nowhere (no matching save location)".to_string()
            } else {
                attempted.join(", ")
            }
        );
    };
    Ok((selected.clone(), candidates))
}

impl SaveReading<'_> {
    /// The save files read, with their sizes and hashes.
    pub fn files(&self) -> &[SnapshotFile] {
        &self.current.files
    }

    /// The save files read: path in the save directory, and contents.
    pub fn contents(&self) -> &[(String, Vec<u8>)] {
        &self.current.contents
    }

    /// The save directory read.
    pub fn dir(&self) -> &Utf8Path {
        Utf8Path::new(&self.source.path)
    }

    /// Keeps retention from removing snapshot `id` after [`Self::take`],
    /// because the caller is about to write its contents into the save.
    pub fn sparing(mut self, id: &str) -> Self {
        self.in_use = Some(id.to_string());
        self
    }

    /// Writes the reading into the store as a snapshot of `kind`.
    ///
    /// Auto-backups and safety snapshots are skipped when an identical
    /// snapshot of the game exists; quicksaves and manual snapshots are
    /// always written. After a write, a quicksave becomes the quick slot,
    /// retention is applied to `kind` (after the quick slot is set, so the
    /// new quicksave is protected), and expired trash is purged as best
    /// effort.
    pub fn take(
        self,
        store: &LockedSnapshotStore<'_>,
        kind: SnapshotKind,
        details: Details,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Taken> {
        let slug = self.game.manifest.slug.clone();
        let skips_identical = matches!(kind, SnapshotKind::Auto | SnapshotKind::Safety);
        // The game's live snapshots, listed once for the identical-snapshot
        // check, location detection and retention. Nothing else in Bonfire
        // writes to the store while this holds the backup-root lock, so the
        // listing stays current once the new snapshot is added to it for
        // retention. A listing that fails stops only an auto-backup or safety
        // snapshot before the write: detection does without, and retention
        // lists again after the write.
        let live = match store.list(Some(&slug), Location::Live) {
            Ok(live) => Some(live),
            Err(error) if skips_identical => return Err(error),
            Err(_) => None,
        };
        if skips_identical
            && let Some(matches) =
                store::find_matching(live.as_deref().unwrap_or_default(), self.files())
        {
            return Ok(Taken::Unchanged {
                matches: matches.clone(),
            });
        }

        let ctx = self.ctx;
        let folder = details
            .folder
            .as_deref()
            .map(|folder| folders::ensure(store, &slug, folder))
            .transpose()?;
        let detected = self.location_format(&details).and_then(|format| {
            self.detected_location(format, store, live.as_deref().unwrap_or_default())
        });
        let metadata = self.metadata(kind, details, folder, detected, now);
        let mut result = self.result(false);
        let (id, dir, metadata) = store.create(&slug, now, &self.current.contents, metadata)?;
        result.snapshot_id = Some(id.to_string());
        result.snapshot_dir = dir.to_string();
        result.metadata = Some(metadata);

        if kind == SnapshotKind::Quick {
            quick::set_current(store, &id)?;
        }
        let settings = ctx.settings();
        let spared = Spared {
            written: Some(&id),
            in_use: self.in_use.as_deref(),
        };
        let removed = match live {
            Some(mut live) => store.get(&id, Location::Live).and_then(|created| {
                store::insert_listed(&mut live, created);
                retention::prune_of(store, &slug, &settings.retention, &[kind], spared, live)
            }),
            None => retention::prune(store, &slug, &settings.retention, &[kind], spared),
        }
        .context("the snapshot was written, but pruning old snapshots failed")?;
        // Best effort: an old trash entry that can't be deleted now will be
        // tried again next time.
        let _ = trash::purge_expired(store, Some(&slug), settings.retention.trash_days, now);
        Ok(Taken::Created {
            backup: result,
            pruned: removed.into_iter().map(|summary| summary.id).collect(),
        })
    }

    /// Writes the reading as a loose manual snapshot into `dir` (`--out`), outside
    /// the store. A folder is recorded but not created.
    pub fn write_loose(
        self,
        dir: &Utf8Path,
        details: Details,
        now: DateTime<Utc>,
    ) -> anyhow::Result<BackupResult> {
        let folder = details
            .folder
            .as_deref()
            .map(folders::normalize_name)
            .transpose()?;
        let dir = prepare_out_dir(dir)?;
        let detected = self.location_format(&details).and_then(|format| {
            let store = self.ctx.snapshots();
            let live = store
                .list(Some(&self.game.manifest.slug), Location::Live)
                .unwrap_or_default();
            self.detected_location(format, &store, &live)
        });
        let metadata = self.metadata(SnapshotKind::Manual, details, folder, detected, now);
        let metadata = snapshot::write(&dir, &self.current.contents, metadata)?;
        let mut result = self.result(false);
        result.snapshot_dir = dir.to_string();
        result.metadata = Some(metadata);
        Ok(result)
    }

    /// A dry run of [`Self::take`]: the snapshot it would create at `now`.
    pub fn preview(
        self,
        store: &SnapshotStore<'_>,
        now: DateTime<Utc>,
    ) -> anyhow::Result<BackupResult> {
        let id = store.preview_id(&self.game.manifest.slug, now)?;
        let mut result = self.result(true);
        result.snapshot_dir = store.dir(&id, Location::Live).to_string();
        result.snapshot_id = Some(id.to_string());
        Ok(result)
    }

    /// A dry run of [`Self::write_loose`] into `dir`.
    pub fn preview_loose(self, dir: &Utf8Path) -> BackupResult {
        let mut result = self.result(true);
        result.snapshot_dir = dir.to_string();
        result
    }

    /// How to read a location from the save: for a game Bonfire can read one
    /// from, unless the player typed one (which always wins).
    fn location_format(&self, details: &Details) -> Option<SaveFormat> {
        if locations::normalize(details.location.as_deref()).is_some() {
            return None;
        }
        self.game.manifest.locations
    }

    /// The location read from the save in `format`. Best effort: `None` on
    /// any doubt. `live` (the game's live snapshots in `store`, newest first)
    /// holds the game's previous snapshot, which tells which character was
    /// played.
    fn detected_location(
        &self,
        format: SaveFormat,
        store: &SnapshotStore<'_>,
        live: &[StoredSnapshot],
    ) -> Option<String> {
        // The game's latest complete snapshot of the same Steam account:
        // another account's says nothing about which of this one's
        // characters was played.
        let previous = live.iter().find_map(|entry| {
            let metadata = entry.metadata.as_ref()?;
            (entry.summary.archive_size.is_some() && metadata.steam_id64 == self.source.steam_id64)
                .then(|| (metadata, store.dir(&entry.id, Location::Live)))
        });
        let recorded = |path: &str| {
            let (metadata, _) = previous.as_ref()?;
            metadata.files.iter().find(|file| file.path == path)
        };
        detect::location(
            format,
            self.contents(),
            // The previous snapshot recorded the file with the same hash as
            // it has now, so it needn't be unzipped to compare.
            |path| recorded(path).is_some_and(|recorded| self.files().contains(recorded)),
            |path| {
                let (metadata, dir) = previous.as_ref()?;
                let recorded = recorded(path)?;
                // Its play times, recorded with it, spare unzipping it.
                if let Some(play_times) = metadata.play_times.get(path) {
                    return Some(*play_times);
                }
                let files = archive::read_entries(&dir.join(PAYLOAD_FILE), &[path]).ok()?;
                (archive::sha256_bytes(&files[0].1) == recorded.sha256)
                    .then(|| detect::play_times(format, &files).remove(path))
                    .flatten()
            },
            previous.as_ref().and_then(|(metadata, _)| {
                metadata
                    .location
                    .as_deref()
                    .filter(|_| metadata.location_source == Some(LocationSource::Detected))
            }),
        )
    }

    fn metadata(
        &self,
        kind: SnapshotKind,
        details: Details,
        folder: Option<String>,
        detected: Option<String>,
        now: DateTime<Utc>,
    ) -> SnapshotMetadata {
        let manifest = self.game.manifest;
        let (location, location_source) = match locations::normalize(details.location.as_deref()) {
            Some(typed) => (Some(typed), Some(LocationSource::Player)),
            None => match locations::normalize(detected.as_deref()) {
                Some(detected) => (Some(detected), Some(LocationSource::Detected)),
                None => (None, None),
            },
        };
        SnapshotMetadata {
            format_version: FORMAT_VERSION,
            game_slug: manifest.slug.clone(),
            game_name: manifest.name.clone(),
            created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            kind,
            label: details.label.filter(|label| !label.trim().is_empty()),
            notes: details.notes.filter(|notes| !notes.trim().is_empty()),
            folder,
            location,
            location_source,
            attempts: 0,
            steam_id64: self.source.steam_id64.clone(),
            source_path: self.source.path.clone(),
            files: self.current.files.clone(),
            // From the same read as `files`, whether or not the location was
            // typed, for the game's next snapshot to compare with.
            play_times: manifest
                .locations
                .map(|format| detect::play_times(format, self.contents()))
                .unwrap_or_default(),
            // Filled in once the payload is written.
            archive_sha256: String::new(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// The result without a snapshot: the caller fills in where it went.
    fn result(&self, dry_run: bool) -> BackupResult {
        let manifest = self.game.manifest;
        BackupResult {
            game_slug: manifest.slug.clone(),
            game_name: manifest.name.clone(),
            dry_run,
            snapshot_id: None,
            snapshot_dir: String::new(),
            source_save_path: self.source.path.clone(),
            files: self.current.files.clone(),
            resolved_candidates: self.candidates.clone(),
            metadata: None,
            activity_warnings: self.activity_warnings.clone(),
        }
    }
}

fn prepare_out_dir(dir: &Utf8Path) -> anyhow::Result<Utf8PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {dir}"))?;
    if dir.join(snapshot::METADATA_FILE).exists() || dir.join(PAYLOAD_FILE).exists() {
        bail!("{dir} already contains a snapshot");
    }
    Ok(dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Fixture, types::RestoreRequest};

    fn reading<'a>(ctx: &'a Context) -> SaveReading<'a> {
        read_save(
            ctx,
            ctx.game("ds3").unwrap(),
            Source::Resolve { steam_id64: None },
        )
        .unwrap()
    }

    fn take_kind(fixture: &Fixture, kind: SnapshotKind) -> Taken {
        let ctx = fixture.ctx();
        let store = ctx.lock_backup_root().unwrap();
        reading(&ctx)
            .take(&store, kind, Details::default(), ctx.now())
            .unwrap()
    }

    fn created_id(taken: Taken) -> String {
        match taken {
            Taken::Created { backup, .. } => backup.snapshot_id.unwrap(),
            Taken::Unchanged { matches } => panic!("expected a write, matched {matches}"),
        }
    }

    #[test]
    fn a_restore_s_safety_snapshot_is_pruned_before_the_restore_applies() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nsafety = 1\n");
        let second_file = fixture.save_dir.join("DS30001.sl2");
        fs::write(&second_file, b"second").unwrap();
        let request = |snapshot: &str| RestoreRequest {
            game_slug: "ds3".into(),
            snapshot: snapshot.into(),
            ..Default::default()
        };
        let manual = fixture.backup("ds3").snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"attempt 1").unwrap();
        let first_safety = crate::api::restore_game(&fixture.ctx(), &request(&manual), false)
            .unwrap()
            .safety_backup
            .unwrap()
            .snapshot_id
            .unwrap();

        // A directory where the snapshot's second file goes makes applying
        // the restore fail after the safety snapshot is taken.
        fs::write(fixture.save_file(), b"attempt 2").unwrap();
        fs::remove_file(&second_file).unwrap();
        fs::create_dir_all(second_file.join("blocker")).unwrap();
        let error = crate::api::restore_game(&fixture.ctx(), &request(&manual), false)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("your previous save is in snapshot"),
            "{error}"
        );

        let ids = live_ids(&fixture);
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&manual));
        assert!(!ids.contains(&first_safety));
    }

    fn live_ids(fixture: &Fixture) -> Vec<String> {
        fixture
            .ctx()
            .snapshots()
            .list(Some("ds3"), Location::Live)
            .unwrap()
            .into_iter()
            .map(|entry| entry.id.to_string())
            .collect()
    }

    #[test]
    fn only_auto_backups_and_safety_snapshots_skip_an_identical_snapshot() {
        let fixture = Fixture::ds3();
        let manual = created_id(take_kind(&fixture, SnapshotKind::Manual));
        for kind in [SnapshotKind::Auto, SnapshotKind::Safety] {
            match take_kind(&fixture, kind) {
                Taken::Unchanged { matches } => assert_eq!(matches.to_string(), manual),
                Taken::Created { .. } => panic!("{kind:?} wrote a duplicate"),
            }
        }
        for kind in [SnapshotKind::Manual, SnapshotKind::Quick] {
            created_id(take_kind(&fixture, kind));
        }
        assert_eq!(live_ids(&fixture).len(), 3);
    }

    #[test]
    fn a_new_quicksave_becomes_the_quick_slot_and_survives_retention() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nquick = 1\n");
        let first = created_id(take_kind(&fixture, SnapshotKind::Quick));
        fs::write(fixture.save_file(), b"changed").unwrap();
        let Taken::Created { backup, pruned } = take_kind(&fixture, SnapshotKind::Quick) else {
            panic!("quicksave was not written");
        };
        let second = backup.snapshot_id.unwrap();
        assert_eq!(pruned, [first]);
        let slot = quick::current(&fixture.ctx().snapshots(), "ds3").unwrap();
        assert_eq!(slot.map(|id| id.to_string()).as_ref(), Some(&second));
        assert_eq!(live_ids(&fixture), [second]);
    }

    #[test]
    fn retention_sees_the_new_snapshot_where_listing_the_store_would() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nauto = 2\n");
        let first = created_id(take_kind(&fixture, SnapshotKind::Auto));
        fs::write(fixture.save_file(), b"second").unwrap();
        fixture.clock.advance(chrono::Duration::seconds(60));
        let second = created_id(take_kind(&fixture, SnapshotKind::Auto));
        // The clock went back, so the new snapshot's ID falls between the
        // others'. Retention still counts it as the newest.
        fixture.write_config("[retention]\nauto = 1\n");
        fs::write(fixture.save_file(), b"third").unwrap();
        fixture.clock.advance(chrono::Duration::seconds(-30));
        let Taken::Created { backup, pruned } = take_kind(&fixture, SnapshotKind::Auto) else {
            panic!("the auto-backup was not written");
        };
        let third = backup.snapshot_id.unwrap();
        assert!(first < third && third < second, "{first} {third} {second}");
        assert_eq!(pruned, [second, first]);
        assert_eq!(live_ids(&fixture), [third]);
    }

    #[test]
    fn loose_writes_and_dry_runs_leave_the_store_alone() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let now = ctx.now();

        let preview = reading(&ctx).preview(&ctx.snapshots(), now).unwrap();
        assert!(preview.dry_run && preview.metadata.is_none());
        assert_eq!(preview.files.len(), 1);
        let id = preview.snapshot_id.unwrap();
        assert!(id.starts_with("ds3/"));
        assert!(!Utf8Path::new(&preview.snapshot_dir).exists());

        let out = fixture.dir.join("loose");
        let preview = reading(&ctx).preview_loose(&out);
        assert_eq!(preview.snapshot_dir, out.as_str());
        assert!(!out.exists());

        let loose = reading(&ctx)
            .write_loose(&out, Details::default(), now)
            .unwrap();
        assert_eq!(loose.snapshot_id, None);
        assert!(out.join(snapshot::METADATA_FILE).is_file());
        assert!(!fixture.backup_root.join("ds3").exists());
        assert!(live_ids(&fixture).is_empty());
    }
}
