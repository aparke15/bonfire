//! Restoring a snapshot into the game's save directory.
//!
//! Only files matching the game's save patterns are written, one at a time,
//! and nothing else in the directory is touched (Steam's
//! `steam_autocloud.vdf`, graphics settings, files the snapshot doesn't
//! have). Each file is written to a temporary file next to its target and
//! renamed over it; if the rename is refused (Windows, file held open by the
//! game) the contents are copied in place instead. Any failure puts back the
//! files already replaced, each kept aside as a hard link to it (as a copy
//! where the file system has no hard links, or the file is written in
//! place).

use crate::{
    archive,
    context::{Context, Game},
    process::{self, ProcessInfo},
    resolve,
    save_files::{self, TEMP_PREFIX},
    snapshot::{self, LoadedSnapshot, SnapshotKind, SnapshotMetadata},
    store::LockedSnapshotStore,
    take::{self, Details, Source, Taken},
    types::*,
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use std::{fs, io::Write};

/// Starts the notes of a safety snapshot. Before 0.1.0-beta.2 this text was
/// the label, which retention still treats as automatic.
pub(crate) const SAFETY_NOTE_PREFIX: &str = "before restoring ";

/// Steam Auto-Cloud writes this into every directory it syncs.
const STEAM_AUTOCLOUD_FILE: &str = "steam_autocloud.vdf";

struct Planned<'a> {
    game: Game<'a>,
    snapshot: LoadedSnapshot,
    target: Option<ResolvedSaveCandidate>,
    result: RestorePlanResult,
}

pub(crate) fn plan(ctx: &Context, request: &RestoreRequest) -> anyhow::Result<RestorePlanResult> {
    Ok(plan_inner(ctx, request, None)?.result)
}

/// Plans the restore. `processes` is the process table when the caller has
/// just read it; otherwise it is read here.
fn plan_inner<'a>(
    ctx: &'a Context,
    request: &RestoreRequest,
    processes: Option<Vec<ProcessInfo>>,
) -> anyhow::Result<Planned<'a>> {
    let game = ctx.game(&request.game_slug)?;
    let manifest = game.manifest;
    let store = ctx.snapshots();
    let mut snapshot = store.load_ref(&store.resolve(&request.snapshot)?)?;
    let mut warnings = Vec::new();

    if !game.installed() {
        warnings.push(RestorePlanWarning::GameNotCurrentlyDetected);
    }

    snapshot.summary.integrity = snapshot::verify(&snapshot.dir, &snapshot.metadata)?;
    if snapshot.summary.integrity == SnapshotIntegrity::Mismatch {
        warnings.push(RestorePlanWarning::SnapshotIntegrityMismatch);
    }

    let patterns = save_files::compile_patterns(&manifest.patterns);
    let (save_entries, skipped): (Vec<_>, Vec<_>) = archive::inventory(&snapshot.archive_path)?
        .into_iter()
        .partition(|entry| save_files::matches_any(&patterns, file_name(&entry.path)));
    if snapshot.metadata.game_slug != manifest.slug || save_entries.is_empty() {
        warnings.push(RestorePlanWarning::SnapshotAppearsIncompatible);
    }

    let candidates = resolve::resolve_save_candidates(
        manifest,
        game.steam_app,
        request.steam_id64.as_deref(),
        ctx.environment(),
    )?;
    if candidates
        .iter()
        .filter(|candidate| candidate.exists)
        .count()
        > 1
    {
        warnings.push(RestorePlanWarning::MultipleCandidateTargets);
        if request.steam_id64.is_none() {
            warnings.push(RestorePlanWarning::AmbiguousSteamId);
        }
    }
    let target = resolve::select_best_candidate(&candidates)
        .or_else(|| (candidates.len() == 1).then(|| &candidates[0]))
        .cloned();
    let target_exists = target.as_ref().is_some_and(|target| target.exists);
    match &target {
        None => warnings.push(RestorePlanWarning::NoRestoreTargetResolved),
        Some(_) if !target_exists => warnings.push(RestorePlanWarning::SaveDirMissing),
        Some(_) => {}
    }
    if let Some(target) = &target {
        warnings.extend(target_warnings(&snapshot.metadata, target));
    }

    let destination = target
        .as_ref()
        .map(|target| Utf8PathBuf::from(&target.path));
    let files_to_restore = save_entries
        .into_iter()
        .map(|entry| RestoreFile {
            action: match &destination {
                Some(dir) if dir.join(&entry.path).exists() => RestoreAction::Overwrite,
                _ => RestoreAction::Create,
            },
            path: entry.path,
            size: entry.size,
        })
        .collect::<Vec<_>>();
    let safety_backup_planned = match &destination {
        Some(dir) if target_exists => {
            !save_files::list_save_files(dir, &manifest.patterns)?.is_empty()
        }
        _ => false,
    };
    let processes = match processes {
        Some(processes) => processes,
        None => ctx.processes().running_processes()?,
    };
    let activity_warnings = process::game_activity_from_processes(manifest, &processes).warnings;
    if !activity_warnings.is_empty() {
        warnings.push(if request.allow_while_running {
            RestorePlanWarning::RestoringWhileRunning
        } else {
            RestorePlanWarning::GameRunning
        });
    }
    let blocking_warnings = warnings
        .iter()
        .copied()
        .filter(RestorePlanWarning::blocks_restore_execution)
        .collect();

    let result = RestorePlanResult {
        target_game_slug: manifest.slug.clone(),
        snapshot: snapshot.summary.clone(),
        restore_destination_path: destination.map(|dir| dir.to_string()),
        target_exists,
        files_to_restore,
        skipped_files: skipped.into_iter().map(|entry| entry.path).collect(),
        safety_backup_planned,
        resolved_candidates: candidates,
        warnings,
        blocking_warnings,
        activity_warnings,
    };
    Ok(Planned {
        game,
        snapshot,
        target,
        result,
    })
}

/// Non-blocking warnings about the chosen save directory: a snapshot from
/// another Steam account, and Steam Cloud managing the directory.
fn target_warnings(
    metadata: &SnapshotMetadata,
    target: &ResolvedSaveCandidate,
) -> Vec<RestorePlanWarning> {
    let mut warnings = Vec::new();
    if let (Some(snapshot_id), Some(target_id)) = (&metadata.steam_id64, &target.steam_id64)
        && snapshot_id != target_id
    {
        warnings.push(RestorePlanWarning::SteamIdMismatch);
    }
    if Utf8Path::new(&target.path)
        .join(STEAM_AUTOCLOUD_FILE)
        .is_file()
    {
        warnings.push(RestorePlanWarning::SteamCloudMayOverwrite);
    }
    warnings
}

/// Restores a snapshot. `store` is the backup-root lock; without it this is
/// a dry run. `processes` is the process table when the caller has just
/// read it; otherwise it is read here, once for the plan and the safety
/// snapshot.
pub(crate) fn restore(
    ctx: &Context,
    store: Option<&LockedSnapshotStore<'_>>,
    request: &RestoreRequest,
    processes: Option<Vec<ProcessInfo>>,
) -> anyhow::Result<RestoreResult> {
    let Planned {
        game,
        snapshot,
        target,
        result: plan,
    } = plan_inner(ctx, request, processes)?;
    if !plan.blocking_warnings.is_empty() {
        let reasons = plan
            .blocking_warnings
            .iter()
            .map(RestorePlanWarning::message)
            .collect::<Vec<_>>();
        bail!("restore blocked: {}", reasons.join("; "));
    }
    let target = target.context("restore destination was not resolved")?;
    let Some(store) = store else {
        return Ok(RestoreResult {
            dry_run: true,
            plan,
            safety_backup: None,
            current_save_matches: None,
            pruned: Vec::new(),
        });
    };

    // Read and check everything before touching the save directory.
    let names = plan
        .files_to_restore
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>();
    let contents = archive::read_entries(&snapshot.archive_path, &names)?;
    for (path, bytes) in &contents {
        let recorded = snapshot
            .metadata
            .files
            .iter()
            .find(|file| &file.path == path);
        match recorded {
            Some(file)
                if file.size == bytes.len() as u64
                    && file.sha256 == archive::sha256_bytes(bytes) => {}
            Some(_) => bail!(
                "{path} in snapshot {} doesn't match its recorded checksum",
                plan.snapshot.id
            ),
            None => bail!(
                "{path} is in the archive of snapshot {} but not in its metadata",
                plan.snapshot.id
            ),
        }
    }

    // Keep the current save unless a snapshot already holds exactly these
    // files (pressing quickload twice, restoring right after a quicksave).
    // Checking the snapshot being restored covers loose snapshots, which
    // `take` can't see; `take` checks the store. Retention runs here, before
    // the restore is applied, and spares both the new safety snapshot and
    // the snapshot being restored.
    let mut safety_backup = None;
    let mut current_save_matches = None;
    let mut pruned = Vec::new();
    if plan.safety_backup_planned {
        let reading = take::read_save(
            ctx,
            game,
            Source::Target(
                target.clone(),
                plan.resolved_candidates.clone(),
                plan.activity_warnings.clone(),
            ),
        )?;
        if reading.files() == snapshot.metadata.files {
            current_save_matches = Some(plan.snapshot.id.clone());
        } else {
            let details = Details {
                // Notes, not a label: labels are the user's, and labeled
                // snapshots are kept forever.
                notes: Some(format!("{SAFETY_NOTE_PREFIX}{}", plan.snapshot.id)),
                ..Default::default()
            };
            match reading.sparing(&plan.snapshot.id).take(
                store,
                SnapshotKind::Safety,
                details,
                ctx.now(),
            )? {
                Taken::Created {
                    backup,
                    pruned: removed,
                } => {
                    safety_backup = Some(backup);
                    pruned = removed;
                }
                Taken::Unchanged { matches } => current_save_matches = Some(matches.to_string()),
            }
        }
    }

    apply(Utf8Path::new(&target.path), &contents).map_err(|error| match &safety_backup {
        Some(backup) => error.context(format!(
            "restore failed; your previous save is in snapshot {}",
            backup.display_id()
        )),
        None => error.context("restore failed"),
    })?;

    Ok(RestoreResult {
        dry_run: false,
        plan,
        safety_backup,
        current_save_matches,
        pruned,
    })
}

/// A file [`apply`] may have changed, and how to undo it.
struct Replaced {
    target: Utf8PathBuf,
    /// The file that was there before, if any, kept aside: a hard link to
    /// it or a copy of it.
    previous: Option<Utf8PathBuf>,
}

/// Writes `files` (relative path, contents) into `dir`, all or nothing.
pub(crate) fn apply(dir: &Utf8Path, files: &[(String, Vec<u8>)]) -> anyhow::Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {dir}"))?;
    let mut replaced = Vec::new();
    let outcome = files
        .iter()
        .try_for_each(|(relative, bytes)| write_file(&dir.join(relative), bytes, &mut replaced));

    let mut cleanup_errors = Vec::new();
    if let Err(error) = outcome {
        for entry in replaced.iter().rev() {
            let undo = match &entry.previous {
                Some(previous) => replace_file(previous, &entry.target),
                None => remove_if_exists(&entry.target),
            };
            if let Err(undo_error) = undo {
                cleanup_errors.push(format!("{}: {undo_error:#}", entry.target));
            }
        }
        remove_temp_files(dir, files);
        if !cleanup_errors.is_empty() {
            return Err(error.context(format!("could not undo: {}", cleanup_errors.join("; "))));
        }
        return Err(error);
    }
    remove_temp_files(dir, files);
    Ok(())
}

/// Puts `bytes` at `target`: written to a temporary file next to it and
/// renamed over it, so `target` always holds a whole file, old or new. When
/// the OS refuses the rename (Windows, the file held open by the game), the
/// contents are written into `target` in place. Adds `target` to `replaced`,
/// with what puts it back, as soon as it may have changed.
fn write_file(target: &Utf8Path, bytes: &[u8], replaced: &mut Vec<Replaced>) -> anyhow::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create {parent}"))?;
    }
    let staged = temp_sibling(target, "new");
    write_synced(&staged, bytes)?;
    let previous = if target.exists() {
        Some(set_aside(target)?)
    } else {
        None
    };
    let Err(rename_error) = fs::rename(&staged, target) else {
        replaced.push(Replaced {
            target: target.to_path_buf(),
            previous: previous.map(Aside::into_path),
        });
        return Ok(());
    };
    // Written in place, the file changes under every name it has, a hard
    // link included, so only a copy can undo that.
    let previous = match previous {
        Some(Aside::Link(link)) => {
            let copy = copy_aside(target)?;
            // Of no more use; when it can't go now, cleanup tries again.
            let _ = fs::remove_file(&link);
            Some(copy)
        }
        Some(Aside::Copy(copy)) => Some(copy),
        None => None,
    };
    replaced.push(Replaced {
        target: target.to_path_buf(),
        previous,
    });
    write_synced(target, bytes).with_context(|| {
        format!("failed to replace {target} (rename failed too: {rename_error})")
    })?;
    remove_if_exists(&staged)
}

/// The file a restore replaces, kept to put back if a later step fails.
enum Aside {
    /// A hard link: a second name for the same file, which copies nothing.
    /// It holds the old contents only while the file is replaced by a
    /// rename, never written to.
    Link(Utf8PathBuf),
    Copy(Utf8PathBuf),
}

impl Aside {
    fn into_path(self) -> Utf8PathBuf {
        match self {
            Self::Link(path) | Self::Copy(path) => path,
        }
    }
}

/// Keeps the file at `target` aside: as a hard link where the file system
/// allows one, else as a copy. The link has its own name, never `old`, so
/// no Bonfire, this one or an earlier one, ever copies into it, which would
/// write into the save itself.
fn set_aside(target: &Utf8Path) -> anyhow::Result<Aside> {
    let link = temp_sibling(target, "link");
    // One left by a restore that was cut short is replaced.
    if remove_if_exists(&link).is_ok() && fs::hard_link(target, &link).is_ok() {
        return Ok(Aside::Link(link));
    }
    copy_aside(target).map(Aside::Copy)
}

fn copy_aside(target: &Utf8Path) -> anyhow::Result<Utf8PathBuf> {
    let copy = temp_sibling(target, "old");
    fs::copy(target, &copy).with_context(|| format!("failed to copy {target} aside"))?;
    Ok(copy)
}

/// Moves `source` over `target`, to put back a file kept aside; falls back
/// to copying the contents into `target` when the OS refuses the rename.
fn replace_file(source: &Utf8Path, target: &Utf8Path) -> anyhow::Result<()> {
    let Err(rename_error) = fs::rename(source, target) else {
        return Ok(());
    };
    let bytes = fs::read(source).with_context(|| format!("failed to read {source}"))?;
    write_synced(target, &bytes).with_context(|| {
        format!("failed to replace {target} (rename failed too: {rename_error})")
    })?;
    remove_if_exists(source)
}

fn write_synced(path: &Utf8Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut file = fs::File::create(path).with_context(|| format!("failed to write {path}"))?;
    file.write_all(bytes)
        .with_context(|| format!("failed to write {path}"))?;
    file.sync_all()
        .with_context(|| format!("failed to flush {path}"))
}

fn remove_if_exists(path: &Utf8Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("failed to remove {path}"))
        }
        _ => Ok(()),
    }
}

fn remove_temp_files(dir: &Utf8Path, files: &[(String, Vec<u8>)]) {
    for (relative, _) in files {
        let target = dir.join(relative);
        for kind in ["new", "link", "old"] {
            let _ = fs::remove_file(temp_sibling(&target, kind));
        }
    }
}

fn temp_sibling(target: &Utf8Path, kind: &str) -> Utf8PathBuf {
    target.with_file_name(format!(
        "{TEMP_PREFIX}{kind}-{}",
        target.file_name().unwrap_or("file")
    ))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn apply_leaves_other_files_alone_and_cleans_up() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("ER0000.sl2"), b"current").unwrap();
        fs::write(dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        fs::write(dir.join("newer.sl2"), b"made after the snapshot").unwrap();

        apply(
            &dir,
            &[
                ("ER0000.sl2".into(), b"restored".to_vec()),
                ("sub/x.sl2".into(), b"nested".to_vec()),
            ],
        )
        .unwrap();

        assert_eq!(fs::read(dir.join("ER0000.sl2")).unwrap(), b"restored");
        assert_eq!(fs::read(dir.join("sub/x.sl2")).unwrap(), b"nested");
        assert_eq!(fs::read(dir.join("steam_autocloud.vdf")).unwrap(), b"steam");
        assert_eq!(
            fs::read(dir.join("newer.sl2")).unwrap(),
            b"made after the snapshot"
        );
        let leftovers = fs::read_dir(dir.as_std_path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX))
            .count();
        assert_eq!(leftovers, 0);
    }

    /// Restore's temporary files left in `dir`.
    fn leftovers(dir: &Utf8Path) -> Vec<String> {
        fs::read_dir(dir.as_std_path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(TEMP_PREFIX))
            .collect()
    }

    #[test]
    fn apply_rolls_back_earlier_files_when_a_later_one_fails() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("a.sl2"), b"old a").unwrap();
        #[cfg(unix)]
        let original =
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(dir.join("a.sl2")).unwrap());
        // A directory where a file should go makes the second write fail.
        fs::create_dir_all(dir.join("b.sl2/blocker")).unwrap();

        let err = apply(
            &dir,
            &[
                ("a.sl2".into(), b"new a".to_vec()),
                ("b.sl2".into(), b"new b".to_vec()),
                ("c.sl2".into(), b"c".to_vec()),
            ],
        )
        .unwrap_err();

        assert!(!format!("{err:#}").is_empty());
        assert_eq!(fs::read(dir.join("a.sl2")).unwrap(), b"old a");
        // Put back from a hard link: the very file that was there, not a
        // copy of it.
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(dir.join("a.sl2")).unwrap()),
            original
        );
        assert!(!dir.join("c.sl2").exists());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
    }

    #[test]
    fn apply_rolls_back_from_a_copy_where_it_cannot_link() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("a.sl2"), b"old a").unwrap();
        // Something in the link's place, which can't be removed, stands in
        // for a file system without hard links.
        let link = dir.join(format!("{TEMP_PREFIX}link-a.sl2"));
        fs::create_dir_all(link.join("blocker")).unwrap();
        fs::create_dir_all(dir.join("b.sl2/blocker")).unwrap();

        apply(&dir, &[("a.sl2".into(), b"new a".to_vec())]).unwrap();
        assert_eq!(fs::read(dir.join("a.sl2")).unwrap(), b"new a");

        apply(
            &dir,
            &[
                ("a.sl2".into(), b"newer a".to_vec()),
                ("b.sl2".into(), b"b".to_vec()),
            ],
        )
        .unwrap_err();
        assert_eq!(fs::read(dir.join("a.sl2")).unwrap(), b"new a");
        assert_eq!(leftovers(&dir), [format!("{TEMP_PREFIX}link-a.sl2")]);
    }

    /// A game that holds its save open without sharing delete: renaming over
    /// the save is refused, writing into it isn't.
    #[cfg(windows)]
    #[test]
    fn a_save_held_open_is_written_in_place_and_rolled_back_from_a_copy() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("a.sl2"), b"old a").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(dir.join("a.sl2"))
            .unwrap();
        assert!(fs::rename(dir.join("a.sl2"), dir.join("moved.sl2")).is_err());

        apply(&dir, &[("a.sl2".into(), b"new a".to_vec())]).unwrap();
        assert_eq!(fs::read(dir.join("a.sl2")).unwrap(), b"new a");
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));

        // Written in place, a.sl2 is put back from a real copy: a hard link
        // would have been overwritten with it.
        fs::create_dir_all(dir.join("b.sl2/blocker")).unwrap();
        let err = apply(
            &dir,
            &[
                ("a.sl2".into(), b"newer a".to_vec()),
                ("b.sl2".into(), b"b".to_vec()),
            ],
        )
        .unwrap_err();
        assert!(!format!("{err:#}").contains("could not undo"), "{err:#}");
        assert_eq!(fs::read(dir.join("a.sl2")).unwrap(), b"new a");
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        drop(held);
    }

    #[test]
    fn a_restore_reads_the_process_table_once() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let snapshot = crate::api::backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        fs::write(fixture.save_file(), b"changed since").unwrap();
        let processes = crate::test_support::CountedProcesses::running("DarkSoulsIII.exe");
        let ctx = fixture.ctx_with(processes.clone());
        let request = RestoreRequest {
            game_slug: "ds3".into(),
            snapshot,
            allow_while_running: true,
            ..Default::default()
        };

        let result = crate::api::restore_game(&ctx, &request, false).unwrap();

        assert_eq!(processes.reads(), 1);
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
        // The safety snapshot reports what the plan saw running.
        let safety = result.safety_backup.unwrap();
        assert_eq!(safety.activity_warnings, result.plan.activity_warnings);
        assert!(!safety.activity_warnings.is_empty());
    }

    fn restore(fixture: &Fixture, snapshot: &str) -> anyhow::Result<RestoreResult> {
        fixture.clock.advance(chrono::Duration::seconds(60));
        let request = RestoreRequest {
            game_slug: "ds3".into(),
            snapshot: snapshot.into(),
            ..Default::default()
        };
        crate::api::restore_game(&fixture.ctx(), &request, false)
    }

    /// A manual snapshot, and the older of the two safety snapshots that
    /// restoring it left, which are all that retention keeps.
    fn full_of_safety_snapshots(fixture: &Fixture) -> (String, String) {
        fixture.write_config("[retention]\nsafety = 2\n");
        let request = BackupRequest {
            game_slug: "ds3".into(),
            ..Default::default()
        };
        let manual = crate::api::backup_game(&fixture.ctx(), &request).unwrap();
        let manual = manual.snapshot_id.unwrap();
        let [oldest, _] = ["first try", "second try"].map(|contents| {
            fs::write(fixture.save_file(), contents).unwrap();
            let result = restore(fixture, &manual).unwrap();
            result.safety_backup.unwrap().snapshot_id.unwrap()
        });
        (manual, oldest)
    }

    #[test]
    fn a_restore_keeps_its_safety_snapshot_when_the_clock_went_back() {
        let fixture = Fixture::ds3();
        let (manual, _) = full_of_safety_snapshots(&fixture);
        fixture.clock.advance(chrono::Duration::days(-30));
        fs::write(fixture.save_file(), b"hours of progress").unwrap();

        let result = restore(&fixture, &manual).unwrap();

        let safety = result.safety_backup.unwrap().snapshot_id.unwrap();
        assert!(!result.pruned.contains(&safety), "{:?}", result.pruned);
        restore(&fixture, &safety).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"hours of progress");
    }

    #[test]
    fn a_failed_restore_keeps_the_snapshot_it_was_restoring() {
        let fixture = Fixture::ds3();
        let second = fixture.save_dir.join("DS30001.sl2");
        fs::write(&second, b"second").unwrap();
        let (_, oldest) = full_of_safety_snapshots(&fixture);
        fs::write(fixture.save_file(), b"current").unwrap();
        // A directory where a file should go makes writing it fail.
        fs::remove_file(&second).unwrap();
        fs::create_dir_all(second.join("blocker")).unwrap();

        restore(&fixture, &oldest).unwrap_err();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"current");

        fs::remove_dir_all(&second).unwrap();
        restore(&fixture, &oldest).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"first try");
    }
}
