//! The application boundary shared by `savectl` and `saveui`. Every function
//! takes a [`Context`]; nothing here prints or reads the environment.

use crate::{
    characters,
    context::Context,
    folders, locations, process, quick,
    quitout::{self, Quit},
    resolve, restore, retention,
    snapshot::{self, LoadedSnapshot, SnapshotKind},
    store::{Location, SnapshotId, SnapshotStore, StoredSnapshot},
    take::{self, Details, Source, Taken},
    trash,
    types::*,
};
use anyhow::Context as _;
use camino::Utf8Path;

/// Lists the installed games: those whose Steam app is installed, and every
/// game without a Steam app (say, one added by the manifest override file).
pub fn detect_games(ctx: &Context) -> anyhow::Result<DetectGamesResult> {
    let processes = ctx.processes().running_processes()?;
    let mut games = Vec::new();
    for manifest in ctx.manifests() {
        let game = ctx.game(&manifest.slug)?;
        if !game.installed() {
            continue;
        }
        let app = game.steam_app;
        games.push(DetectGame {
            name: manifest.name.clone(),
            slug: manifest.slug.clone(),
            steam_appid: app.map(|app| app.appid),
            installed_name: app.map(|app| app.name.clone()),
            install_dir: app.map(|app| app.install_dir.to_string()),
            save_candidates: resolve::resolve_save_candidates(
                manifest,
                app,
                None,
                ctx.environment(),
            )?,
            activity_warnings: process::game_activity_from_processes(manifest, &processes).warnings,
            characters: manifest.characters.is_some(),
        });
    }
    Ok(DetectGamesResult { games })
}

pub fn backup_game(ctx: &Context, request: &BackupRequest) -> anyhow::Result<BackupResult> {
    let request = &BackupRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    };
    let game = ctx.game(&request.game_slug)?;
    let reading = take::read_save(
        ctx,
        game,
        Source::Resolve {
            steam_id64: request.steam_id64.clone(),
        },
    )?;
    let details = Details {
        label: request.label.clone(),
        notes: request.notes.clone(),
        folder: request.folder.clone(),
        location: request.location.clone(),
    };
    let now = ctx.now();
    let out = request.out_dir.as_deref().map(Utf8Path::new);
    match (request.dry_run, out) {
        (true, Some(out)) => Ok(reading.preview_loose(out)),
        (true, None) => reading.preview(&ctx.snapshots(), now),
        (false, Some(out)) => reading.write_loose(out, details, now),
        (false, None) => {
            let store = ctx.lock_backup_root()?;
            match reading.take(&store, SnapshotKind::Manual, details, now)? {
                Taken::Created { backup, .. } => Ok(backup),
                Taken::Unchanged { .. } => unreachable!("manual snapshots are always written"),
            }
        }
    }
}

pub fn plan_restore(ctx: &Context, request: &RestoreRequest) -> anyhow::Result<RestorePlanResult> {
    restore::plan(ctx, &with_configured_account(ctx, request))
}

/// Restores a snapshot. Blocking plan warnings abort before anything is
/// written; the current save files are snapshotted first whenever the
/// restore would overwrite them.
pub fn restore_game(
    ctx: &Context,
    request: &RestoreRequest,
    dry_run: bool,
) -> anyhow::Result<RestoreResult> {
    let store = (!dry_run).then(|| ctx.lock_backup_root()).transpose()?;
    restore::restore(
        ctx,
        store.as_ref(),
        &with_configured_account(ctx, request),
        None,
    )
}

/// `request`, restoring into the configured Steam account when it names
/// none.
fn with_configured_account(ctx: &Context, request: &RestoreRequest) -> RestoreRequest {
    RestoreRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    }
}

/// `request`, acting on the configured Steam account when it names none.
fn with_configured_quick_account(ctx: &Context, request: &QuickRequest) -> QuickRequest {
    QuickRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    }
}

/// Snapshots the save files as a quicksave and makes it the current quick
/// slot. Works while the game is running (the read waits for the files to
/// settle). Older quicksaves beyond `[retention] quick` are pruned.
pub fn quicksave(ctx: &Context, request: &QuickRequest) -> anyhow::Result<QuicksaveResult> {
    let request = &with_configured_quick_account(ctx, request);
    let store = ctx.lock_backup_root()?;
    let game = ctx.game(&request.game_slug)?;
    let reading = take::read_save(
        ctx,
        game,
        Source::Resolve {
            steam_id64: request.steam_id64.clone(),
        },
    )?;
    match reading.take(&store, SnapshotKind::Quick, Details::default(), ctx.now())? {
        Taken::Created { backup, pruned } => Ok(QuicksaveResult { backup, pruned }),
        Taken::Unchanged { .. } => unreachable!("quicksaves are always written"),
    }
}

/// Restores the current quick slot. Allowed while the game is running: at
/// the title screen the game reads the save when a character is loaded, so
/// the plan carries [`RestorePlanWarning::RestoringWhileRunning`] as a note.
/// Restores into the Steam account the request names, else the configured
/// one, else the one the quicksave came from.
///
/// With [`QuickRequest::quit_out_first`], a supported game with a character
/// loaded is first quit to the title screen (see [`quitout`]), and the
/// restore waits for the save the game writes on the way. Nothing is
/// restored when that fails, since the game would overwrite it. With no
/// character loaded it restores at once and sets
/// [`QuickloadResult::maybe_loading`].
pub fn quickload(ctx: &Context, request: &QuickRequest) -> anyhow::Result<QuickloadResult> {
    let request = &with_configured_quick_account(ctx, request);
    let game = ctx.game(&request.game_slug)?;
    // The process table the quitout read, for the restore to go on with
    // when there was nothing to quit out of. After a quitout and its wait,
    // the restore reads it again.
    let mut processes = None;
    let quit = if request.quit_out_first {
        // Leave the game only when there's something to load.
        quick_slot(&ctx.snapshots(), &request.game_slug)?;
        let mut quit = || {
            let seen = ctx.processes().running_processes()?;
            let quit = quitout::quit_and_wait(ctx, game, &seen)?;
            if quit != Quit::Done {
                processes = Some(seen);
            }
            anyhow::Ok(quit)
        };
        quit().context("couldn't quit to the title screen first, so nothing was loaded")?
    } else {
        Quit::NotNeeded
    };
    let store = ctx.lock_backup_root()?;
    let (snapshot_id, loaded) = quick_slot(&store, &request.game_slug)?;
    let mut restore = restore::restore(
        ctx,
        Some(&store),
        &RestoreRequest {
            game_slug: request.game_slug.clone(),
            snapshot: snapshot_id.to_string(),
            steam_id64: request.steam_id64.clone().or(loaded.metadata.steam_id64),
            allow_while_running: true,
        },
        processes,
    )?;
    let attempts = store
        .update_metadata(&snapshot_id, |metadata| {
            metadata.attempts = metadata.attempts.saturating_add(1);
        })
        .with_context(|| {
            format!("the save was restored, but updating the attempt count on {snapshot_id} failed")
        })?
        .summary
        .attempts;
    restore.plan.snapshot.attempts = attempts;
    Ok(QuickloadResult {
        snapshot_id: snapshot_id.to_string(),
        attempts,
        quit_out: quit == Quit::Done,
        maybe_loading: quit == Quit::NoCharacter,
        restore,
    })
}

/// The snapshot quickload restores, loaded.
fn quick_slot(
    store: &SnapshotStore<'_>,
    game_slug: &str,
) -> anyhow::Result<(SnapshotId, LoadedSnapshot)> {
    let snapshot_id = quick::current(store, game_slug)?
        .with_context(|| format!("no quicksave for {game_slug} yet; quicksave first"))?;
    let loaded = store.load(&snapshot_id).with_context(|| {
        format!("the current quicksave {snapshot_id} can't be used; quicksave or select another")
    })?;
    Ok((snapshot_id, loaded))
}

/// Quits the running game to its title screen at once (instant quitout),
/// when a character is loaded; otherwise changes nothing. Fails for a game
/// quitout doesn't support, one that isn't running, and one whose memory
/// can't be opened (see [`crate::memory`]).
pub fn quitout(ctx: &Context, game_slug: &str) -> anyhow::Result<QuitoutResult> {
    let game = ctx.game(game_slug)?;
    Ok(QuitoutResult {
        game_slug: game_slug.to_string(),
        quit_out: quitout::quit(ctx, game)?,
    })
}

/// The game's quicksaves and which snapshot quickload restores. An unreadable
/// quick slot leaves the list available so the player can choose a new one.
pub fn quick_slots(ctx: &Context, game_slug: &str) -> anyhow::Result<QuickSlotsResult> {
    ctx.game(game_slug)?;
    let store = ctx.snapshots();
    let live = store.list(Some(game_slug), Location::Live)?;
    Ok(quick_slots_of(&store, game_slug, &live))
}

/// [`quick_slots`] given the game's live snapshots.
fn quick_slots_of(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    live: &[StoredSnapshot],
) -> QuickSlotsResult {
    let quicksaves = live
        .iter()
        .filter(|entry| quick::is_quicksave(entry))
        .collect::<Vec<_>>();
    let (current, problem) = match quick::read_slot(store, game_slug) {
        Ok(Some(id)) => (Some(id.to_string()), None),
        Ok(None) => (quicksaves.first().map(|entry| entry.id.to_string()), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    QuickSlotsResult {
        game_slug: game_slug.to_string(),
        current,
        problem,
        quicksaves: quicksaves
            .into_iter()
            .map(|entry| entry.summary.clone())
            .collect(),
    }
}

/// Chooses which snapshot quickload restores: step to an older or newer
/// quicksave, back to the newest, or any snapshot of the game.
pub fn select_quick(
    ctx: &Context,
    game_slug: &str,
    selection: &QuickSelection,
) -> anyhow::Result<QuickSlotsResult> {
    ctx.game(game_slug)?;
    let store = ctx.lock_backup_root()?;
    let id = quick::resolve_selection(&store, game_slug, selection)?;
    quick::set_current(&store, &id)?;
    drop(store);
    quick_slots(ctx, game_slug)
}

/// Takes an `Auto` snapshot unless the save files already match an existing
/// snapshot of the game. Older auto snapshots beyond `[retention] auto` are
/// pruned. [`crate::watch::AutoBackup`] calls this.
pub fn auto_backup(ctx: &Context, request: &AutoBackupRequest) -> anyhow::Result<AutoBackupResult> {
    let request = &AutoBackupRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    };
    let game = ctx.game(&request.game_slug)?;
    let store = ctx.lock_backup_root()?;
    let reading = take::read_save(
        ctx,
        game,
        Source::Resolve {
            steam_id64: request.steam_id64.clone(),
        },
    )?;
    Ok(
        match reading.take(&store, SnapshotKind::Auto, Details::default(), ctx.now())? {
            Taken::Created { backup, pruned } => AutoBackupResult {
                snapshot: Some(backup),
                unchanged_since: None,
                pruned,
            },
            Taken::Unchanged { matches } => AutoBackupResult {
                snapshot: None,
                unchanged_since: Some(matches.to_string()),
                pruned: Vec::new(),
            },
        },
    )
}

/// Applies `[retention]` to every automatic kind, for one game or all.
pub fn prune(ctx: &Context, game_slug: Option<&str>, dry_run: bool) -> anyhow::Result<PruneResult> {
    let slugs = match game_slug {
        Some(slug) => vec![ctx.game(slug)?.manifest.slug.clone()],
        None => ctx
            .manifests()
            .iter()
            .map(|manifest| manifest.slug.clone())
            .collect(),
    };
    let settings = ctx.settings();
    let mut removed = Vec::new();
    let mut purged_trash = Vec::new();
    if dry_run {
        let store = ctx.snapshots();
        for slug in slugs {
            let rotated = retention::rotated(
                &store,
                &slug,
                &settings.retention,
                &retention::AUTOMATIC_KINDS,
            )?;
            removed.extend(rotated.into_iter().map(|entry| entry.summary));
        }
    } else {
        let store = ctx.lock_backup_root()?;
        for slug in slugs {
            removed.extend(retention::prune(
                &store,
                &slug,
                &settings.retention,
                &retention::AUTOMATIC_KINDS,
                retention::Spared::default(),
            )?);
        }
        purged_trash =
            trash::purge_expired(&store, game_slug, settings.retention.trash_days, ctx.now())?
                .iter()
                .map(ToString::to_string)
                .collect();
    }
    Ok(PruneResult {
        dry_run,
        retention: settings.retention,
        removed,
        purged_trash,
    })
}

/// The character slots in a game's live save or in a snapshot, for games
/// whose manifest names a character format.
pub fn list_characters(
    ctx: &Context,
    request: &CharactersRequest,
) -> anyhow::Result<CharactersResult> {
    let request = &CharactersRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    };
    characters::list(ctx, request)
}

/// Copies a character from the live save or a snapshot into a slot of the
/// live save. Refused while the game runs; the live save is kept as a
/// safety snapshot first.
pub fn copy_character(
    ctx: &Context,
    request: &CopyCharacterRequest,
) -> anyhow::Result<CopyCharacterResult> {
    let request = &CopyCharacterRequest {
        steam_id64: ctx.steam_id64_for(&request.game_slug, request.steam_id64.as_deref()),
        ..request.clone()
    };
    let store = ctx.lock_backup_root()?;
    characters::copy(ctx, &store, request)
}

/// Moves a snapshot to its game's trash, where it stays for `[retention]
/// trash_days`. Deleting the quickload slot makes quickload use the newest
/// quicksave.
pub fn delete_snapshot(ctx: &Context, id: &str) -> anyhow::Result<SnapshotSummary> {
    let id = SnapshotId::parse(id)?;
    trash::move_to_trash(&ctx.lock_backup_root()?, &id, ctx.now())
}

/// Lists the trash of one game or all, most recently deleted first.
pub fn list_trash(ctx: &Context, game_slug: Option<&str>) -> anyhow::Result<ListTrashResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    let settings = ctx.settings();
    Ok(ListTrashResult {
        backup_root: settings.backup_root.to_string(),
        trash_days: settings.retention.trash_days,
        entries: trash::list(&ctx.snapshots(), game_slug, settings.retention.trash_days)?,
    })
}

/// Moves a snapshot from the trash back into the backup root.
pub fn restore_from_trash(ctx: &Context, id: &str) -> anyhow::Result<SnapshotSummary> {
    let id = SnapshotId::parse(id)?;
    ctx.lock_backup_root()?.untrash(&id)
}

/// Deletes trashed snapshots for good: `ids`, or the whole trash of one game
/// or all. A dry run lists what would be deleted. Asking for an ID that
/// isn't in the trash fails before anything is deleted.
pub fn empty_trash(
    ctx: &Context,
    game_slug: Option<&str>,
    ids: Option<&[String]>,
    dry_run: bool,
) -> anyhow::Result<EmptyTrashResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    let ids = ids
        .map(|ids| {
            ids.iter()
                .map(|id| SnapshotId::parse(id))
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .transpose()?;
    let ids = if dry_run {
        trash::select(&ctx.snapshots(), game_slug, ids.as_deref())?
    } else {
        trash::delete_forever(&ctx.lock_backup_root()?, game_slug, ids.as_deref())?
    };
    Ok(EmptyTrashResult {
        dry_run,
        ids: ids.iter().map(ToString::to_string).collect(),
    })
}

/// A game's folders with their snapshot counts.
pub fn list_folders(ctx: &Context, game_slug: &str) -> anyhow::Result<ListFoldersResult> {
    let slug = &ctx.game(game_slug)?.manifest.slug;
    let store = ctx.snapshots();
    folders_of(&store, slug, &store.list(Some(slug), Location::Live)?)
}

/// [`list_folders`] given the game's live snapshots.
fn folders_of(
    store: &SnapshotStore<'_>,
    game_slug: &str,
    live: &[StoredSnapshot],
) -> anyhow::Result<ListFoldersResult> {
    Ok(ListFoldersResult {
        game_slug: game_slug.to_string(),
        folders: folders::count(folders::read(store, game_slug)?, live)
            .into_iter()
            .map(|(name, snapshot_count)| FolderInfo {
                name,
                snapshot_count,
            })
            .collect(),
        unfiled_count: live
            .iter()
            .filter(|entry| entry.summary.folder.is_none())
            .count(),
    })
}

/// A game's snapshots, quick slot, folders and trash: [`list_snapshots`],
/// [`quick_slots`], [`list_folders`] and [`list_trash`] in one pass over
/// the backup root, which matters once a game has hundreds of snapshots.
pub fn game_snapshots(ctx: &Context, game_slug: &str) -> anyhow::Result<GameSnapshotsResult> {
    let slug = &ctx.game(game_slug)?.manifest.slug;
    let store = ctx.snapshots();
    let live = store.list(Some(slug), Location::Live)?;
    Ok(GameSnapshotsResult {
        quick: quick_slots_of(&store, slug, &live),
        folders: folders_of(&store, slug, &live)?,
        trash: trash::list(&store, Some(slug), ctx.settings().retention.trash_days)?,
        snapshots: live.into_iter().map(|entry| entry.summary).collect(),
    })
}

/// Creates a folder (or finds it, ignoring letter case) and returns its name.
pub fn create_folder(ctx: &Context, game_slug: &str, name: &str) -> anyhow::Result<FolderResult> {
    ctx.game(game_slug)?;
    Ok(FolderResult {
        folder: folders::ensure(&ctx.lock_backup_root()?, game_slug, name)?,
    })
}

/// Renames a folder, refiling its snapshots; renaming onto an existing
/// folder merges them. Returns the new name.
pub fn rename_folder(
    ctx: &Context,
    game_slug: &str,
    from: &str,
    to: &str,
) -> anyhow::Result<FolderResult> {
    ctx.game(game_slug)?;
    Ok(FolderResult {
        folder: folders::rename(&ctx.lock_backup_root()?, game_slug, from, to)?,
    })
}

/// Removes a folder; its snapshots stay, unfiled. Returns how many.
pub fn remove_folder(
    ctx: &Context,
    game_slug: &str,
    name: &str,
) -> anyhow::Result<RemoveFolderResult> {
    ctx.game(game_slug)?;
    Ok(RemoveFolderResult {
        unfiled: folders::remove(&ctx.lock_backup_root()?, game_slug, name)?,
    })
}

/// Files a snapshot in a folder (created if needed), or with `None` unfiles it.
pub fn move_snapshot(
    ctx: &Context,
    id: &str,
    folder: Option<&str>,
) -> anyhow::Result<SnapshotSummary> {
    let id = SnapshotId::parse(id)?;
    folders::move_snapshot(&ctx.lock_backup_root()?, &id, folder)
}

/// Sets or (with `None` or an empty label) clears a snapshot's label.
pub fn label_snapshot(
    ctx: &Context,
    id: &str,
    label: Option<&str>,
) -> anyhow::Result<SnapshotSummary> {
    let id = SnapshotId::parse(id)?;
    let label = label
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_string);
    Ok(ctx
        .lock_backup_root()?
        .update_metadata(&id, |metadata| metadata.label = label)?
        .summary)
}

/// A game's locations in use on live snapshots with their counts, grouped
/// ignoring letter case and showing the first spelling seen.
pub fn list_locations(ctx: &Context, game_slug: &str) -> anyhow::Result<ListLocationsResult> {
    ctx.game(game_slug)?;
    let locations = locations::list(&ctx.snapshots(), game_slug)?;
    Ok(ListLocationsResult {
        game_slug: game_slug.to_string(),
        locations,
    })
}

/// Sets or (with `None` or an empty value) clears the location of one or more
/// live snapshots of the same game.
pub fn set_location<S: AsRef<str>>(
    ctx: &Context,
    ids: &[S],
    location: Option<&str>,
) -> anyhow::Result<SetLocationResult> {
    let ids = ids
        .iter()
        .map(|id| SnapshotId::parse(id.as_ref()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    locations::set(&ctx.lock_backup_root()?, &ids, location)
}

/// Renames a location across every snapshot of `game_slug`, including
/// snapshots in the trash. Matching ignores letter case.
pub fn rename_location(
    ctx: &Context,
    game_slug: &str,
    from: &str,
    to: &str,
) -> anyhow::Result<RenameLocationResult> {
    ctx.game(game_slug)?;
    locations::rename(&ctx.lock_backup_root()?, game_slug, from, to)
}

/// Sets a snapshot's attempt count (pass `0` to reset it).
pub fn set_snapshot_attempts(
    ctx: &Context,
    id: &str,
    attempts: u32,
) -> anyhow::Result<SnapshotSummary> {
    let id = SnapshotId::parse(id)?;
    Ok(ctx
        .lock_backup_root()?
        .update_metadata(&id, |metadata| metadata.attempts = attempts)?
        .summary)
}

/// Lists snapshots of one game or all, newest first, keeping those that
/// `filter` matches.
pub fn list_snapshots(
    ctx: &Context,
    game_slug: Option<&str>,
    filter: &SnapshotFilter,
) -> anyhow::Result<ListSnapshotsResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    let backup_root = &ctx.settings().backup_root;
    Ok(ListSnapshotsResult {
        backup_root: backup_root.to_string(),
        snapshots: ctx
            .snapshots()
            .list(game_slug, Location::Live)?
            .into_iter()
            .map(|entry| entry.summary)
            .filter(|snapshot| filter.matches(snapshot))
            .collect(),
    })
}

/// Describes one snapshot, verifying its archive checksum.
pub fn show_snapshot(ctx: &Context, reference: &str) -> anyhow::Result<ShowSnapshotResult> {
    describe(ctx, reference, true)
}

/// Describes one snapshot from its metadata, without hashing its archive:
/// its integrity stays [`crate::types::SnapshotIntegrity::Unchecked`] (or
/// `Unavailable`).
pub fn describe_snapshot(ctx: &Context, reference: &str) -> anyhow::Result<ShowSnapshotResult> {
    describe(ctx, reference, false)
}

fn describe(ctx: &Context, reference: &str, verify: bool) -> anyhow::Result<ShowSnapshotResult> {
    let store = ctx.snapshots();
    let (dir, mut summary, metadata) = store.summarize(&store.resolve(reference)?);
    if verify
        && let Some(metadata) = &metadata
        && summary.archive_size.is_some()
    {
        summary.integrity = snapshot::verify(&dir, metadata)?;
    }
    Ok(ShowSnapshotResult {
        snapshot: summary,
        metadata,
    })
}

pub fn effective_settings(ctx: &Context) -> EffectiveSettingsResult {
    let settings = ctx.settings();
    EffectiveSettingsResult {
        config_path: settings.config_path.as_ref().map(ToString::to_string),
        config_loaded: settings.config_loaded,
        backup_root: settings.backup_root.to_string(),
        steam_root_override: settings
            .steam_root_override
            .as_ref()
            .map(ToString::to_string),
        manifests_path: settings.manifests_path.as_ref().map(ToString::to_string),
        manifests_loaded: ctx.manifests_overridden(),
        retention: settings.retention,
    }
}

pub fn check_game_activity(
    ctx: &Context,
    game_slug: Option<&str>,
) -> anyhow::Result<CheckGameActivityResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    process::check_game_activity(ctx.manifests(), game_slug, ctx.processes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        snapshot::{METADATA_FILE, PAYLOAD_FILE, SnapshotKind},
        test_support::{Fixture, STEAM_ID, write_raw_zip},
    };
    use std::fs;

    fn backup(fixture: &Fixture) -> BackupResult {
        fixture.backup("ds3")
    }

    fn backup_of(ctx: &Context, steam_id64: Option<&str>) -> BackupResult {
        backup_game(
            ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: steam_id64.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn restore_request(snapshot: &str) -> RestoreRequest {
        RestoreRequest {
            game_slug: "ds3".into(),
            snapshot: snapshot.into(),
            ..Default::default()
        }
    }

    fn destination(plan: &RestorePlanResult) -> Option<&Utf8Path> {
        plan.restore_destination_path.as_deref().map(Utf8Path::new)
    }

    #[test]
    fn detect_lists_installed_games_with_activity() {
        let fixture = Fixture::ds3();
        let result = detect_games(&fixture.ctx_running("DarkSoulsIII.exe")).unwrap();

        assert_eq!(result.games.len(), 1);
        assert_eq!(result.games[0].slug, "ds3");
        assert_eq!(result.games[0].activity_warnings.len(), 1);
    }

    #[test]
    fn detect_lists_games_without_steam_from_the_override_file() {
        let fixture = Fixture::ds3();
        let saves = fixture.dir.join("custom-saves");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("slot.sav"), b"save").unwrap();
        fs::create_dir_all(fixture.dir.join("config")).unwrap();
        // Templates use `/` on every OS.
        let template = saves.as_str().replace('\\', "/");
        fs::write(
            fixture.dir.join("config/games.json"),
            format!(
                r#"[{{ "name": "Custom", "slug": "custom", "ids": null,
                      "save_locations": {{ "windows": ["{template}"], "linux": ["{template}"] }},
                      "patterns": ["*.sav"], "notes": null }}]"#
            ),
        )
        .unwrap();

        let games = detect_games(&fixture.ctx()).unwrap().games;
        // Built-in games whose Steam app isn't installed stay hidden.
        let slugs = games
            .iter()
            .map(|game| game.slug.as_str())
            .collect::<Vec<_>>();
        assert_eq!(slugs, ["ds3", "custom"]);
        let custom = &games[1];
        assert_eq!(custom.steam_appid, None);
        assert_eq!(custom.installed_name, None);
        assert_eq!(custom.install_dir, None);
        assert_eq!(custom.save_candidates.len(), 1);
        assert_eq!(
            custom.save_candidates[0].path,
            resolve::native_separators(saves.as_str(), cfg!(windows))
        );
        assert!(custom.save_candidates[0].exists);
        assert_eq!(custom.save_candidates[0].matched_patterns, ["*.sav"]);
    }

    #[test]
    fn backup_writes_versioned_metadata_and_only_save_files() {
        let fixture = Fixture::ds3();
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        fs::write(fixture.save_dir.join("GraphicsConfig.xml"), b"gfx").unwrap();

        let result = backup(&fixture);

        let dir = camino::Utf8PathBuf::from(&result.snapshot_dir);
        assert!(dir.starts_with(&fixture.backup_root));
        // Snapshot IDs are `<game>/<name>` on every OS.
        assert_eq!(
            result.snapshot_id,
            Some(format!("ds3/{}", dir.file_name().unwrap()))
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(METADATA_FILE)).unwrap()).unwrap();
        assert_eq!(metadata["format_version"], 1);
        assert_eq!(metadata["kind"], "manual");
        assert_eq!(metadata["steam_id64"], STEAM_ID);
        assert_eq!(metadata["files"][0]["path"], "DS30000.sl2");
        assert!(
            metadata["files"][0]["sha256"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );
        assert!(
            !metadata.to_string().contains(fixture.backup_root.as_str()),
            "no absolute backup-root paths"
        );
        let inventory = crate::archive::inventory(&dir.join(PAYLOAD_FILE)).unwrap();
        assert_eq!(
            inventory
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            ["DS30000.sl2"]
        );
    }

    #[test]
    fn backup_uses_secondary_steam_library() {
        let fixture = Fixture::ds3_in_secondary_library();
        let result = backup(&fixture);
        assert!(camino::Utf8Path::new(&result.source_save_path).starts_with(&fixture.save_dir));
    }

    #[test]
    fn backup_out_dir_writes_a_complete_snapshot_that_restores() {
        let fixture = Fixture::ds3();
        let out = fixture.dir.join("exported");
        let result = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                out_dir: Some(out.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.snapshot_id, None);
        assert!(out.join(METADATA_FILE).is_file());

        fs::write(fixture.save_file(), b"changed").unwrap();
        restore_game(&fixture.ctx(), &restore_request(out.as_str()), false).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    }

    #[test]
    fn backup_with_no_save_files_fails() {
        let fixture = Fixture::ds3();
        fs::remove_file(fixture.save_file()).unwrap();
        fs::write(fixture.save_dir.join("unrelated.txt"), b"x").unwrap();

        let err = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("no save"), "{err}");
    }

    #[test]
    fn unknown_game_lists_known_slugs() {
        let fixture = Fixture::ds3();
        let err = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "nope".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("known games"));
    }

    #[test]
    fn plan_restore_from_a_fresh_backup_is_clean() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);

        let plan = plan_restore(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
        )
        .unwrap();

        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        assert_eq!(plan.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(
            plan.files_to_restore,
            vec![RestoreFile {
                path: "DS30000.sl2".into(),
                size: 9,
                action: RestoreAction::Overwrite
            }]
        );
        assert_eq!(destination(&plan), Some(fixture.save_dir.as_path()));
        assert!(plan.safety_backup_planned);
    }

    #[test]
    fn restoring_into_another_account_warns_without_blocking() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second live save");
        let backup = backup_of(&fixture.ctx(), Some(STEAM_ID));
        let request = RestoreRequest {
            steam_id64: Some("76561198000000001".into()),
            ..restore_request(backup.snapshot_id.as_deref().unwrap())
        };

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(destination(&plan), Some(other.as_path()));
        assert_eq!(plan.warnings, vec![RestorePlanWarning::SteamIdMismatch]);
        assert!(plan.blocking_warnings.is_empty());

        restore_game(&fixture.ctx(), &request, false).unwrap();
        assert_eq!(fs::read(other.join("DS30000.sl2")).unwrap(), b"fake save");
    }

    #[test]
    fn steam_cloud_managed_target_warns_without_blocking() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        let request = restore_request(backup.snapshot_id.as_deref().unwrap());

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(
            plan.warnings,
            vec![RestorePlanWarning::SteamCloudMayOverwrite]
        );
        assert!(plan.blocking_warnings.is_empty());

        restore_game(&fixture.ctx(), &request, false).unwrap();
    }

    #[test]
    fn plan_restore_reports_missing_snapshot() {
        let fixture = Fixture::ds3();
        let err = plan_restore(&fixture.ctx(), &restore_request("ds3/does-not-exist")).unwrap_err();
        assert!(err.to_string().contains("snapshot not found"));
    }

    #[test]
    fn plan_restore_warns_when_game_is_not_installed() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::remove_file(fixture.steam_root.join("steamapps/appmanifest_374320.acf")).unwrap();

        let plan = plan_restore(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
        )
        .unwrap();

        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::GameNotCurrentlyDetected)
        );
        match crate::Os::host() {
            // The Proton prefix lives in the Steam library, so without the
            // game there is nowhere to restore to.
            crate::Os::Linux => {
                assert!(
                    plan.warnings
                        .contains(&RestorePlanWarning::NoRestoreTargetResolved)
                );
                assert!(plan.restore_destination_path.is_none());
            }
            // `%APPDATA%` doesn't depend on the install.
            crate::Os::Windows => assert_eq!(destination(&plan), Some(fixture.save_dir.as_path())),
        }
    }

    #[test]
    fn ambiguous_target_blocks_restore_without_writing() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second live save");
        let backup = backup_of(&fixture.ctx(), Some(STEAM_ID));
        let snapshot = backup.snapshot_id.unwrap();

        let plan = plan_restore(&fixture.ctx(), &restore_request(&snapshot)).unwrap();
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::MultipleCandidateTargets)
        );
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::AmbiguousSteamId)
        );

        let err = restore_game(&fixture.ctx(), &restore_request(&snapshot), false).unwrap_err();
        assert!(err.to_string().contains("restore blocked"));
        assert_eq!(
            fs::read(other.join("DS30001.sl2")).unwrap(),
            b"second live save"
        );
    }

    /// The game is installed, but it hasn't made its save folder yet.
    #[test]
    fn restore_on_a_new_pc_uses_the_snapshots_account() {
        let fixture = Fixture::ds3();
        let id = backup(&fixture).snapshot_id.unwrap();
        fs::remove_dir_all(&fixture.save_dir).unwrap();

        let result = restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap();

        assert_eq!(destination(&result.plan), Some(fixture.save_dir.as_path()));
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    }

    #[test]
    fn restore_without_any_known_account_is_refused() {
        let fixture = Fixture::ds3();
        let id = backup(&fixture).snapshot_id.unwrap();
        let metadata = fixture.backup_root.join(&id).join("metadata.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
        json["steam_id64"] = serde_json::Value::Null;
        fs::write(&metadata, json.to_string()).unwrap();
        fs::remove_dir_all(&fixture.save_dir).unwrap();

        let plan = plan_restore(&fixture.ctx(), &restore_request(&id)).unwrap();
        assert_eq!(
            plan.blocking_warnings,
            [RestorePlanWarning::NoRestoreTargetResolved]
        );
        assert_eq!(destination(&plan), None);
        restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap_err();
        let folders = fs::read_dir(fixture.save_dir.parent().unwrap()).unwrap();
        assert_eq!(folders.count(), 0);
    }

    #[test]
    fn explicit_steam_id_for_new_account_creates_the_directory() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let request = RestoreRequest {
            steam_id64: Some("76561198000000001".into()),
            ..restore_request(backup.snapshot_id.as_deref().unwrap())
        };

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(
            plan.warnings,
            vec![
                RestorePlanWarning::SaveDirMissing,
                RestorePlanWarning::SteamIdMismatch
            ]
        );
        assert!(plan.blocking_warnings.is_empty());
        assert!(!plan.safety_backup_planned);

        let result = restore_game(&fixture.ctx(), &request, false).unwrap();
        assert!(result.safety_backup.is_none());
        // DS3 names account folders with the hex SteamID64.
        let new_dir = fixture.save_dir.with_file_name("01100001025e4c01");
        assert_eq!(fs::read(new_dir.join("DS30000.sl2")).unwrap(), b"fake save");
    }

    const OTHER_STEAM_ID: &str = "76561198000000001";

    /// Two accounts with saves; `[steam_ids]` picks the second.
    fn two_accounts_configured_for_the_second() -> (Fixture, camino::Utf8PathBuf) {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account(OTHER_STEAM_ID, b"second live save");
        fixture.write_config(&format!("[steam_ids]\nds3 = \"{OTHER_STEAM_ID}\"\n"));
        (fixture, other)
    }

    fn source(result: &BackupResult) -> &camino::Utf8Path {
        camino::Utf8Path::new(&result.source_save_path)
    }

    #[test]
    fn requests_without_an_account_use_the_configured_one() {
        let (fixture, other) = two_accounts_configured_for_the_second();
        let ctx = fixture.ctx();

        let backup = backup(&fixture);
        assert_eq!(source(&backup), other);
        assert_eq!(
            backup.metadata.unwrap().steam_id64.as_deref(),
            Some(OTHER_STEAM_ID)
        );

        let quicksave = quicksave(&ctx, &QuickRequest::new("ds3")).unwrap();
        assert_eq!(source(&quicksave.backup), other);

        let auto = auto_backup(
            &ctx,
            &AutoBackupRequest {
                game_slug: "ds3".into(),
                steam_id64: None,
            },
        )
        .unwrap();
        // The second account's files are already backed up; the first
        // account's never were.
        assert!(auto.snapshot.is_none(), "{auto:?}");

        // A quicksave of the first account, then quickload: the configured
        // account beats the one the quicksave came from.
        let first = quicksave_of(&ctx, Some(STEAM_ID));
        assert_eq!(source(&first.backup), fixture.save_dir);
        let loaded = quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        assert_eq!(loaded.snapshot_id, first.backup.snapshot_id.unwrap());
        assert_eq!(fs::read(other.join("DS30000.sl2")).unwrap(), b"fake save");

        let plan = plan_restore(&ctx, &restore_request(&loaded.snapshot_id)).unwrap();
        assert_eq!(destination(&plan), Some(other.as_path()));
        assert!(
            !plan
                .warnings
                .contains(&RestorePlanWarning::AmbiguousSteamId),
            "{:?}",
            plan.warnings
        );
        restore_game(&ctx, &restore_request(&loaded.snapshot_id), false).unwrap();
    }

    fn quicksave_of(ctx: &Context, steam_id64: Option<&str>) -> QuicksaveResult {
        quicksave(
            ctx,
            &QuickRequest {
                steam_id64: steam_id64.map(str::to_string),
                ..QuickRequest::new("ds3")
            },
        )
        .unwrap()
    }

    #[test]
    fn an_explicit_account_beats_the_configured_one() {
        let (fixture, other) = two_accounts_configured_for_the_second();
        let ctx = fixture.ctx();

        let backup = backup_of(&ctx, Some(STEAM_ID));
        assert_eq!(source(&backup), fixture.save_dir);

        let auto = auto_backup(
            &ctx,
            &AutoBackupRequest {
                game_slug: "ds3".into(),
                steam_id64: Some(STEAM_ID.into()),
            },
        )
        .unwrap();
        assert_eq!(auto.unchanged_since, backup.snapshot_id);

        let quick = quicksave_of(&ctx, Some(STEAM_ID));
        assert_eq!(source(&quick.backup), fixture.save_dir);

        fs::write(fixture.save_file(), b"died").unwrap();
        let request = QuickRequest {
            steam_id64: Some(STEAM_ID.into()),
            ..QuickRequest::new("ds3")
        };
        quickload(&ctx, &request).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
        assert!(!other.join("DS30000.sl2").exists());

        let request = RestoreRequest {
            steam_id64: Some(STEAM_ID.into()),
            ..restore_request(backup.snapshot_id.as_deref().unwrap())
        };
        let plan = plan_restore(&ctx, &request).unwrap();
        assert_eq!(destination(&plan), Some(fixture.save_dir.as_path()));
    }

    #[test]
    fn restore_overwrites_saves_keeps_other_files_and_takes_safety_backup() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_file(), b"current save").unwrap();
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        fs::write(fixture.save_dir.join("DS30001.sl2"), b"newer slot").unwrap();

        let result = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap();

        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
        assert_eq!(
            fs::read(fixture.save_dir.join("steam_autocloud.vdf")).unwrap(),
            b"steam"
        );
        assert_eq!(
            fs::read(fixture.save_dir.join("DS30001.sl2")).unwrap(),
            b"newer slot"
        );
        let safety = result.safety_backup.unwrap();
        let safety_meta = safety.metadata.unwrap();
        assert_eq!(safety_meta.kind, SnapshotKind::Safety);
        assert_eq!(safety_meta.label, None);
        assert_eq!(
            safety_meta.notes.as_deref(),
            Some(format!("before restoring {}", backup.snapshot_id.unwrap()).as_str())
        );
        let saved = crate::archive::read_entries(
            &camino::Utf8PathBuf::from(&safety.snapshot_dir).join(PAYLOAD_FILE),
            &["DS30000.sl2", "DS30001.sl2"],
        )
        .unwrap();
        assert_eq!(saved[0].1, b"current save");
        assert_eq!(saved[1].1, b"newer slot");
    }

    #[test]
    fn restore_dry_run_writes_nothing() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_file(), b"current save").unwrap();

        let result = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            true,
        )
        .unwrap();

        assert!(result.dry_run && result.safety_backup.is_none());
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"current save");
        assert_eq!(
            list_snapshots(&fixture.ctx(), None, &SnapshotFilter::All)
                .unwrap()
                .snapshots
                .len(),
            1
        );
    }

    #[test]
    fn tampered_archive_blocks_restore() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        write_raw_zip(
            &camino::Utf8PathBuf::from(&backup.snapshot_dir).join(PAYLOAD_FILE),
            &[("DS30000.sl2", b"tampered")],
        );
        fs::write(fixture.save_file(), b"live save").unwrap();

        let err = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap_err();

        assert!(err.to_string().contains("checksum"), "{err}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"live save");
    }

    #[test]
    fn archive_path_traversal_is_rejected_before_writing() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        write_raw_zip(&dir.join(PAYLOAD_FILE), &[("../escape.sl2", b"escape")]);
        fixture.rewrite_archive_hash(&dir);
        fs::write(fixture.save_file(), b"live save").unwrap();

        let err = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap_err();

        assert!(err.to_string().contains("unsafe zip entry path"), "{err}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"live save");
        assert!(
            !fixture
                .save_dir
                .parent()
                .unwrap()
                .join("escape.sl2")
                .exists()
        );
    }

    #[test]
    fn snapshot_for_another_game_is_blocked() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        write_raw_zip(&dir.join(PAYLOAD_FILE), &[("notes.txt", b"not a save")]);
        fixture.rewrite_archive_hash(&dir);

        let plan = plan_restore(&fixture.ctx(), &restore_request(dir.as_str())).unwrap();
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::SnapshotAppearsIncompatible)
        );
        assert_eq!(plan.skipped_files, vec!["notes.txt"]);
    }

    #[test]
    fn restore_is_blocked_while_the_game_runs_unless_allowed() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let id = backup.snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"in progress").unwrap();
        let ctx = fixture.ctx_running("DarkSoulsIII.exe");

        let plan = plan_restore(&ctx, &restore_request(&id)).unwrap();
        assert_eq!(plan.activity_warnings.len(), 1);
        assert_eq!(
            plan.blocking_warnings,
            vec![RestorePlanWarning::GameRunning]
        );
        let err = restore_game(&ctx, &restore_request(&id), false).unwrap_err();
        assert!(err.to_string().contains("title screen"), "{err}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"in progress");

        let allowed = RestoreRequest {
            allow_while_running: true,
            ..restore_request(&id)
        };
        let result = restore_game(&ctx, &allowed, false).unwrap();
        assert!(result.plan.blocking_warnings.is_empty());
        assert!(
            result
                .plan
                .warnings
                .contains(&RestorePlanWarning::RestoringWhileRunning)
        );
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    }

    #[test]
    fn backup_is_allowed_while_the_game_runs() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx_running("DarkSoulsIII.exe");
        let backup = backup_of(&ctx, None);
        assert_eq!(backup.activity_warnings.len(), 1);
        assert!(backup.snapshot_id.is_some());
    }

    #[test]
    fn listing_is_newest_first_filters_by_game_and_does_not_hash() {
        let fixture = Fixture::ds3();
        let first = backup(&fixture);
        let second = backup(&fixture);
        fs::create_dir_all(fixture.backup_root.join("elden-ring/20000101T000000.000Z")).unwrap();

        let all = list_snapshots(&fixture.ctx(), None, &SnapshotFilter::All).unwrap();
        assert_eq!(all.snapshots.len(), 3);
        let ds3 = list_snapshots(&fixture.ctx(), Some("ds3"), &SnapshotFilter::All)
            .unwrap()
            .snapshots;
        assert_eq!(
            ds3.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            [second.snapshot_id.unwrap(), first.snapshot_id.unwrap()]
        );
        assert!(
            ds3.iter()
                .all(|s| s.integrity == SnapshotIntegrity::Unchecked)
        );
        assert_eq!(ds3[0].kind, Some(SnapshotKind::Manual));
    }

    #[test]
    fn incomplete_snapshot_lists_with_warning_and_cannot_be_restored() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        fs::remove_file(dir.join(METADATA_FILE)).unwrap();
        let id = backup.snapshot_id.unwrap();

        let listed = list_snapshots(&fixture.ctx(), None, &SnapshotFilter::All)
            .unwrap()
            .snapshots;
        assert_eq!(listed[0].warnings, vec![SnapshotWarning::MissingMetadata]);
        assert_eq!(listed[0].integrity, SnapshotIntegrity::Unavailable);
        let err = plan_restore(&fixture.ctx(), &restore_request(&id)).unwrap_err();
        assert!(err.to_string().contains("incomplete snapshot"));
    }

    #[test]
    fn show_verifies_the_archive_and_describe_does_not() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let id = backup.snapshot_id.unwrap();
        let integrity = |verify: bool| {
            let shown = if verify {
                show_snapshot(&fixture.ctx(), &id)
            } else {
                describe_snapshot(&fixture.ctx(), &id)
            };
            let shown = shown.unwrap();
            assert_eq!(shown.metadata.unwrap().files.len(), 1);
            shown.snapshot.integrity
        };
        assert_eq!(integrity(true), SnapshotIntegrity::Verified);

        write_raw_zip(
            &camino::Utf8PathBuf::from(&backup.snapshot_dir).join(PAYLOAD_FILE),
            &[("DS30000.sl2", b"x")],
        );
        assert_eq!(integrity(true), SnapshotIntegrity::Mismatch);
        assert_eq!(integrity(false), SnapshotIntegrity::Unchecked);
    }

    fn quicksave_with(fixture: &Fixture, contents: &[u8]) -> String {
        fs::write(fixture.save_file(), contents).unwrap();
        quicksave(&fixture.ctx(), &QuickRequest::new("ds3"))
            .unwrap()
            .backup
            .snapshot_id
            .unwrap()
    }

    #[test]
    fn restoring_over_an_identical_save_takes_no_safety_snapshot() {
        let fixture = Fixture::ds3();
        let id = backup(&fixture).snapshot_id.unwrap();

        let result = restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap();
        assert!(result.safety_backup.is_none());
        assert_eq!(result.current_save_matches.as_deref(), Some(id.as_str()));

        // A save that matches some other snapshot is already kept too.
        let other = quicksave_with(&fixture, b"other");
        let result = restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap();
        assert!(result.safety_backup.is_none());
        assert_eq!(result.current_save_matches, Some(other));
        assert_eq!(fixture.kinds(), [SnapshotKind::Quick, SnapshotKind::Manual]);
    }

    #[test]
    fn safety_snapshots_are_pruned_to_the_retention_count() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nsafety = 2\n");
        let id = backup(&fixture).snapshot_id.unwrap();
        let mut pruned = Vec::new();
        let mut safety = Vec::new();
        for step in 0..4 {
            fs::write(fixture.save_file(), format!("attempt {step}")).unwrap();
            let result = restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap();
            safety.push(result.safety_backup.unwrap().snapshot_id.unwrap());
            pruned.extend(result.pruned);
            if step == 0 {
                // Older versions labelled safety snapshots themselves: that
                // label doesn't keep one from being rotated.
                let label = format!("{}{id}", crate::restore::SAFETY_NOTE_PREFIX);
                label_snapshot(&fixture.ctx(), &safety[0], Some(&label)).unwrap();
            }
        }
        assert_eq!(pruned.len(), 2);
        assert!(pruned.contains(&safety[0]), "{pruned:?}");
        assert_eq!(
            fixture.kinds(),
            [
                SnapshotKind::Safety,
                SnapshotKind::Safety,
                SnapshotKind::Manual
            ]
        );
    }

    #[test]
    fn quickload_restores_the_last_quicksave_while_the_game_runs() {
        let fixture = Fixture::ds3();
        let saved = quicksave_with(&fixture, b"before the boss");
        fs::write(fixture.save_file(), b"died to the boss").unwrap();
        let ctx = fixture.ctx_running("DarkSoulsIII.exe");

        let result = quickload(&ctx, &QuickRequest::new("ds3")).unwrap();

        assert_eq!(result.snapshot_id, saved);
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"before the boss");
        assert!(
            result
                .restore
                .plan
                .warnings
                .contains(&RestorePlanWarning::RestoringWhileRunning)
        );
        let safety = result.restore.safety_backup.unwrap();
        assert_eq!(safety.metadata.unwrap().kind, SnapshotKind::Safety);

        // Pressing quickload again changes nothing and adds no snapshot.
        let again = quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        assert!(again.restore.safety_backup.is_none());
        assert_eq!(fixture.kinds(), [SnapshotKind::Safety, SnapshotKind::Quick]);
    }

    #[test]
    fn quickload_without_a_quicksave_explains_what_to_do() {
        let fixture = Fixture::ds3();
        let err = quickload(&fixture.ctx(), &QuickRequest::new("ds3")).unwrap_err();
        assert!(err.to_string().contains("quicksave first"), "{err}");
    }

    /// Dark Souls III running, with the fake memory and quick timings.
    fn quitout_ctx(fixture: &Fixture, memory: &quitout::fake::FakeMemory) -> Context {
        fixture
            .ctx_running("DarkSoulsIII.exe")
            .with_memory_provider(memory.clone())
            .with_quitout_policy(quitout::QuitoutPolicy {
                poll: std::time::Duration::from_millis(5),
                quiet: std::time::Duration::from_millis(10),
                save_grace: std::time::Duration::from_millis(20),
                ..quitout::QuitoutPolicy::default()
            })
    }

    fn quit_out_first() -> QuickRequest {
        QuickRequest {
            quit_out_first: true,
            ..QuickRequest::new("ds3")
        }
    }

    #[test]
    fn quickload_can_quit_out_first() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        let saved = quicksave_with(&fixture, b"before the boss");
        fs::write(fixture.save_file(), b"died to the boss").unwrap();
        let mut game = FakeGame::ds3(true);
        game.unload_on_write = Some(FakeGame::ds3_player());
        let memory = FakeMemory::new(game);

        let result = quickload(&quitout_ctx(&fixture, &memory), &quit_out_first()).unwrap();

        assert!(result.quit_out);
        assert_eq!(result.snapshot_id, saved);
        assert_eq!(memory.game().writes, [(FakeGame::ds3_flag(), vec![1])]);
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"before the boss");
        assert_eq!(result.attempts, 1);
    }

    #[test]
    fn quickload_at_the_title_screen_loads_without_quitting_out() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        quicksave_with(&fixture, b"before the boss");
        fs::write(fixture.save_file(), b"died to the boss").unwrap();
        let memory = FakeMemory::new(FakeGame::ds3(false));

        let result = quickload(&quitout_ctx(&fixture, &memory), &quit_out_first()).unwrap();

        assert!(!result.quit_out);
        // A loading screen would look the same.
        assert!(result.maybe_loading);
        assert!(memory.game().writes.is_empty());
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"before the boss");
    }

    /// The character is gone at once, the game's save comes a little later.
    #[test]
    fn quickload_right_after_a_quitout_waits_for_the_save() {
        use quitout::fake::{FakeGame, FakeMemory};
        use std::{thread, time::Duration};
        let fixture = Fixture::ds3();
        quicksave_with(&fixture, b"before the boss");
        let mut game = FakeGame::ds3(true);
        game.unload_on_write = Some(FakeGame::ds3_player());
        let policy = quitout::QuitoutPolicy {
            poll: Duration::from_millis(5),
            quiet: Duration::from_millis(50),
            ..quitout::QuitoutPolicy::default()
        };
        let ctx = quitout_ctx(&fixture, &FakeMemory::new(game)).with_quitout_policy(policy);

        assert!(quitout(&ctx, "ds3").unwrap().quit_out);
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(200));
                fs::write(fixture.save_file(), b"saved on the way out").unwrap();
            });
            quickload(&ctx, &quit_out_first()).unwrap();
        });

        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"before the boss");
    }

    #[test]
    fn quickload_reads_the_process_table_again_only_after_quitting_out() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        quicksave_with(&fixture, b"before the boss");
        let mut deaths = 0;
        let mut quickload_reads = |game: FakeGame, request: &QuickRequest| {
            deaths += 1;
            fs::write(fixture.save_file(), format!("died {deaths} times")).unwrap();
            let processes = crate::test_support::CountedProcesses::running("DarkSoulsIII.exe");
            let ctx = quitout_ctx(&fixture, &FakeMemory::new(game))
                .with_process_provider(processes.clone());
            let result = quickload(&ctx, request).unwrap();
            assert_eq!(fs::read(fixture.save_file()).unwrap(), b"before the boss");
            assert_eq!(
                result.maybe_loading,
                request.quit_out_first && !result.quit_out
            );
            assert!(result.restore.safety_backup.is_some());
            (result.quit_out, processes.reads())
        };

        assert_eq!(
            quickload_reads(FakeGame::ds3(true), &QuickRequest::new("ds3")),
            (false, 1)
        );
        // At the title screen: the restore goes on with the quitout's table.
        assert_eq!(
            quickload_reads(FakeGame::ds3(false), &quit_out_first()),
            (false, 1)
        );
        // After the wait for the title screen, the restore looks again.
        let mut game = FakeGame::ds3(true);
        game.unload_on_write = Some(FakeGame::ds3_player());
        assert_eq!(quickload_reads(game, &quit_out_first()), (true, 2));
    }

    #[test]
    fn quickload_loads_nothing_when_it_cannot_quit_out() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        quicksave_with(&fixture, b"before the boss");
        fs::write(fixture.save_file(), b"died to the boss").unwrap();
        let mut game = FakeGame::ds3(true);
        game.refuse = Some("Linux didn't let Bonfire open the game's memory".into());
        let memory = FakeMemory::new(game);

        let error = quickload(&quitout_ctx(&fixture, &memory), &quit_out_first()).unwrap_err();

        let error = format!("{error:#}");
        assert!(
            error.contains("couldn't quit to the title screen first"),
            "{error}"
        );
        assert!(error.contains("didn't let Bonfire"), "{error}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"died to the boss");
    }

    #[test]
    fn quickload_without_a_quicksave_never_quits_out() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));

        let error = quickload(&quitout_ctx(&fixture, &memory), &quit_out_first()).unwrap_err();

        assert!(error.to_string().contains("quicksave first"), "{error}");
        assert!(memory.game().writes.is_empty());
    }

    #[test]
    fn quitout_reports_whether_a_character_was_loaded() {
        use quitout::fake::{FakeGame, FakeMemory};
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));
        let ctx = quitout_ctx(&fixture, &memory);

        assert!(quitout(&ctx, "ds3").unwrap().quit_out);
        assert_eq!(memory.game().writes, [(FakeGame::ds3_flag(), vec![1])]);

        let memory = FakeMemory::new(FakeGame::ds3(false));
        let ctx = quitout_ctx(&fixture, &memory);
        let result = quitout(&ctx, "ds3").unwrap();
        assert_eq!(
            result,
            QuitoutResult {
                game_slug: "ds3".into(),
                quit_out: false,
            }
        );
        assert!(memory.game().writes.is_empty());
        assert!(quitout(&ctx, "nope").is_err());
    }

    #[test]
    fn quickload_uses_the_quicksave_s_steam_account() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second account");
        fs::write(fixture.save_file(), b"first account").unwrap();
        quicksave_of(&fixture.ctx(), Some(STEAM_ID));
        fs::write(fixture.save_file(), b"changed").unwrap();

        quickload(&fixture.ctx(), &QuickRequest::new("ds3")).unwrap();

        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"first account");
        assert_eq!(
            fs::read(other.join("DS30001.sl2")).unwrap(),
            b"second account"
        );
    }

    #[test]
    fn the_quick_slot_can_step_through_quicksaves_and_pick_any_snapshot() {
        let fixture = Fixture::ds3();
        let manual = backup(&fixture).snapshot_id.unwrap();
        let first = quicksave_with(&fixture, b"one");
        let second = quicksave_with(&fixture, b"two");
        let third = quicksave_with(&fixture, b"three");
        let ctx = fixture.ctx();
        let select = |selection| select_quick(&ctx, "ds3", &selection).unwrap().current;

        assert_eq!(
            quick_slots(&ctx, "ds3").unwrap().current,
            Some(third.clone())
        );
        assert_eq!(select(QuickSelection::Older), Some(second.clone()));
        assert_eq!(select(QuickSelection::Older), Some(first.clone()));
        assert!(select_quick(&ctx, "ds3", &QuickSelection::Older).is_err());
        assert_eq!(select(QuickSelection::Newer), Some(second.clone()));

        quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"two");

        assert_eq!(
            select(QuickSelection::Snapshot(manual.clone())),
            Some(manual)
        );
        quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
        assert_eq!(select(QuickSelection::Newer), Some(first));
        assert_eq!(select(QuickSelection::Newest), Some(third.clone()));

        // A new quicksave becomes current.
        let fourth = quicksave_with(&fixture, b"four");
        let slots = quick_slots(&ctx, "ds3").unwrap();
        assert_eq!(slots.current, Some(fourth));
        assert_eq!(slots.quicksaves.len(), 4);
    }

    #[test]
    fn selecting_a_snapshot_of_another_game_fails() {
        let fixture = Fixture::ds3();
        let out = fixture.dir.join("exported");
        backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                out_dir: Some(out.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let err = select_quick(
            &fixture.ctx(),
            "ds3",
            &QuickSelection::Snapshot(out.to_string()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("not a snapshot of ds3"), "{err}");
    }

    #[test]
    fn retention_keeps_manual_labeled_filed_and_quick_slot_snapshots() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nquick = 0\n");
        let manual = backup(&fixture).snapshot_id.unwrap();
        let slot = quicksave_with(&fixture, b"slot");
        let labeled = quicksave_with(&fixture, b"labeled");
        label_snapshot(&fixture.ctx(), &labeled, Some("before Margit")).unwrap();
        let filed = quicksave_with(&fixture, b"filed");
        move_snapshot(&fixture.ctx(), &filed, Some("Bosses")).unwrap();
        // A location protects nothing.
        let located = quicksave_with(&fixture, b"located");
        set_location(&fixture.ctx(), &[&located], Some("Stormhill")).unwrap();
        let newest = quicksave_with(&fixture, b"newest");
        select_quick(
            &fixture.ctx(),
            "ds3",
            &QuickSelection::Snapshot(slot.clone()),
        )
        .unwrap();
        fixture.write_config("[retention]\nquick = 1\n");

        let ids = |result: PruneResult| {
            result
                .removed
                .into_iter()
                .map(|snapshot| snapshot.id)
                .collect::<Vec<_>>()
        };
        let dry = prune(&fixture.ctx(), Some("ds3"), true).unwrap();
        assert_eq!(ids(dry), std::slice::from_ref(&located));
        assert_eq!(ids_of(&fixture).len(), 6);

        let pruned = prune(&fixture.ctx(), None, false).unwrap();
        assert_eq!(ids(pruned), [located]);
        assert_eq!(ids_of(&fixture), [newest, filed, labeled, slot, manual]);
    }

    #[test]
    fn a_corrupt_quick_slot_is_reported_until_something_replaces_it() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let manual = backup(&fixture).snapshot_id.unwrap();
        let newest = quicksave_with(&fixture, b"one");
        let path = fixture.backup_root.join("ds3/quick.json");

        fs::write(&path, b"{").unwrap();
        // The quicksaves stay visible, with none selected.
        let slots = quick_slots(&ctx, "ds3").unwrap();
        assert_eq!(slots.current, None);
        assert!(slots.problem.unwrap().contains("quick.json is unreadable"));
        assert_eq!(slots.quicksaves[0].id, newest);
        let err = quickload(&ctx, &QuickRequest::new("ds3")).unwrap_err();
        assert!(format!("{err:#}").contains("quick.json"), "{err:#}");
        for selection in [QuickSelection::Older, QuickSelection::Newer] {
            let err = select_quick(&ctx, "ds3", &selection).unwrap_err();
            assert!(format!("{err:#}").contains("quick.json"), "{err:#}");
        }

        // Selecting a snapshot or the newest quicksave replaces it.
        for (selection, expected) in [
            (QuickSelection::Snapshot(manual.clone()), manual),
            (QuickSelection::Newest, newest.clone()),
        ] {
            fs::write(&path, b"{").unwrap();
            let slots = select_quick(&ctx, "ds3", &selection).unwrap();
            assert_eq!(slots.current.as_ref(), Some(&expected));
            assert_eq!(slots.problem, None);
            let loaded = quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
            assert_eq!(loaded.snapshot_id, expected);
        }

        // So does a quicksave.
        fs::write(&path, b"{").unwrap();
        let next = quicksave_with(&fixture, b"two");
        assert_eq!(
            quickload(&ctx, &QuickRequest::new("ds3"))
                .unwrap()
                .snapshot_id,
            next
        );

        // Only a missing quick slot file falls back to the newest quicksave.
        fs::remove_file(path).unwrap();
        let slots = quick_slots(&ctx, "ds3").unwrap();
        assert_eq!(slots.current, Some(next));
        assert_eq!(slots.problem, None);
    }

    #[test]
    fn labels_can_be_set_and_cleared_without_breaking_the_snapshot() {
        let fixture = Fixture::ds3();
        let id = backup(&fixture).snapshot_id.unwrap();

        let summary = label_snapshot(&fixture.ctx(), &id, Some("  Margit  ")).unwrap();
        assert_eq!(summary.label.as_deref(), Some("Margit"));
        let shown = show_snapshot(&fixture.ctx(), &id).unwrap();
        assert_eq!(shown.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(shown.metadata.unwrap().label.as_deref(), Some("Margit"));

        let summary = label_snapshot(&fixture.ctx(), &id, Some("")).unwrap();
        assert_eq!(summary.label, None);
    }

    fn ids_of(fixture: &Fixture) -> Vec<String> {
        ids_matching(&fixture.ctx(), SnapshotFilter::All)
    }

    fn ids_matching(ctx: &Context, filter: SnapshotFilter) -> Vec<String> {
        list_snapshots(ctx, Some("ds3"), &filter)
            .unwrap()
            .snapshots
            .into_iter()
            .map(|snapshot| snapshot.id)
            .collect()
    }

    #[test]
    fn deleted_snapshots_go_to_the_trash_and_come_back() {
        let fixture = Fixture::ds3();
        let first = quicksave_with(&fixture, b"one");
        let second = quicksave_with(&fixture, b"two");

        // Deleting the quickload slot falls back to the newest quicksave.
        delete_snapshot(&fixture.ctx(), &second).unwrap();
        assert_eq!(ids_of(&fixture), std::slice::from_ref(&first));
        assert_eq!(
            quick_slots(&fixture.ctx(), "ds3")
                .unwrap()
                .current
                .as_deref(),
            Some(first.as_str())
        );
        let trash = list_trash(&fixture.ctx(), Some("ds3")).unwrap();
        assert_eq!(trash.trash_days, 30);
        assert_eq!(trash.entries.len(), 1);
        assert_eq!(trash.entries[0].summary.id, second);
        assert_eq!(trash.entries[0].summary.kind, Some(SnapshotKind::Quick));
        let expiry = |days: u32| {
            fixture.write_config(&format!("[retention]\ntrash_days = {days}\n"));
            let mut trash = list_trash(&fixture.ctx(), Some("ds3")).unwrap();
            trash.entries.remove(0).expires_at
        };
        // Follows the current setting, not the one when it was deleted.
        assert_eq!(expiry(7).as_deref(), Some("2026-01-08T12:00:00.000Z"));
        assert_eq!(expiry(0), None);
        assert_eq!(expiry(30).as_deref(), Some("2026-01-31T12:00:00.000Z"));
        // Trashed snapshots can't be restored or used as IDs directly.
        assert!(plan_restore(&fixture.ctx(), &restore_request(&second)).is_err());
        assert!(plan_restore(&fixture.ctx(), &restore_request("ds3/.trash")).is_err());

        let restored = restore_from_trash(&fixture.ctx(), &second).unwrap();
        assert_eq!(restored.id, second);
        assert_eq!(ids_of(&fixture), [second.clone(), first.clone()]);
        assert!(list_trash(&fixture.ctx(), None).unwrap().entries.is_empty());
        let shown = show_snapshot(&fixture.ctx(), &second).unwrap();
        assert_eq!(shown.snapshot.integrity, SnapshotIntegrity::Verified);

        delete_snapshot(&fixture.ctx(), &first).unwrap();
        assert!(restore_from_trash(&fixture.ctx(), "ds3/../x").is_err());
        assert_eq!(
            empty_trash(&fixture.ctx(), Some("ds3"), None, false)
                .unwrap()
                .ids,
            [first]
        );
        assert!(list_trash(&fixture.ctx(), None).unwrap().entries.is_empty());
    }

    #[test]
    fn trash_past_its_days_is_purged_by_prune() {
        let fixture = Fixture::ds3();
        let id = backup(&fixture).snapshot_id.unwrap();
        delete_snapshot(&fixture.ctx(), &id).unwrap();
        // Not expired yet.
        assert!(
            prune(&fixture.ctx(), None, false)
                .unwrap()
                .purged_trash
                .is_empty()
        );
        fixture.clock.advance(chrono::Duration::days(31));
        assert_eq!(
            prune(&fixture.ctx(), None, false).unwrap().purged_trash,
            [id]
        );
        // 0 days keeps trash forever.
        fixture.write_config("[retention]\ntrash_days = 0\n");
        let id = backup(&fixture).snapshot_id.unwrap();
        delete_snapshot(&fixture.ctx(), &id).unwrap();
        fixture.clock.advance(chrono::Duration::days(10_000));
        assert!(
            prune(&fixture.ctx(), None, false)
                .unwrap()
                .purged_trash
                .is_empty()
        );
    }

    #[test]
    fn folders_can_be_created_renamed_merged_and_removed() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        assert_eq!(
            create_folder(&ctx, "ds3", " Bosses ").unwrap().folder,
            "Bosses"
        );
        create_folder(&ctx, "ds3", "Empty").unwrap();
        let a = backup(&fixture).snapshot_id.unwrap();
        let b = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                folder: Some("bosses".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        move_snapshot(&ctx, &a, Some("Any%")).unwrap();

        let names = |ctx: &Context| {
            list_folders(ctx, "ds3")
                .unwrap()
                .folders
                .into_iter()
                .map(|folder| (folder.name, folder.snapshot_count))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&ctx),
            [
                ("Bosses".to_string(), 1),
                ("Empty".to_string(), 0),
                ("Any%".to_string(), 1)
            ]
        );
        assert_eq!(list_folders(&ctx, "ds3").unwrap().unfiled_count, 0);
        // The archive is untouched by refiling.
        let shown = show_snapshot(&ctx, &a).unwrap();
        assert_eq!(shown.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(shown.snapshot.folder.as_deref(), Some("Any%"));

        assert_eq!(
            rename_folder(&ctx, "ds3", "any%", "Speedruns")
                .unwrap()
                .folder,
            "Speedruns"
        );
        // Renaming onto an existing folder merges.
        assert_eq!(
            rename_folder(&ctx, "ds3", "Speedruns", "BOSSES")
                .unwrap()
                .folder,
            "Bosses"
        );
        assert_eq!(
            names(&ctx),
            [("Bosses".to_string(), 2), ("Empty".to_string(), 0)]
        );
        assert_eq!(remove_folder(&ctx, "ds3", "Bosses").unwrap().unfiled, 2);
        assert_eq!(names(&ctx), [("Empty".to_string(), 0)]);
        assert_eq!(ids_of(&fixture).len(), 2);
        assert!(show_snapshot(&ctx, &b).unwrap().snapshot.folder.is_none());
        let unfiled = list_snapshots(&ctx, Some("ds3"), &SnapshotFilter::Unfiled).unwrap();
        assert_eq!(unfiled.snapshots.len(), 2);
        assert!(create_folder(&ctx, "ds3", "a/b").is_err());
        assert!(remove_folder(&ctx, "ds3", "missing").is_err());
    }

    #[test]
    fn the_snapshot_filter_matches_folders_ignoring_case() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let filed = backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                folder: Some("Any%".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        fs::write(fixture.save_file(), b"second").unwrap();
        let unfiled = backup(&fixture).snapshot_id.unwrap();

        let ids = |filter| ids_matching(&ctx, filter);
        assert_eq!(ids(SnapshotFilter::All), [unfiled.clone(), filed.clone()]);
        assert_eq!(ids(SnapshotFilter::Unfiled), [unfiled]);
        assert_eq!(ids(SnapshotFilter::Folder(" any% ".into())), [filed]);
        assert!(ids(SnapshotFilter::Folder("Bosses".into())).is_empty());
    }

    #[test]
    fn emptying_the_trash_can_be_previewed() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let first = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"second").unwrap();
        let second = backup(&fixture).snapshot_id.unwrap();
        delete_snapshot(&ctx, &first).unwrap();
        delete_snapshot(&ctx, &second).unwrap();

        let preview = empty_trash(&ctx, Some("ds3"), None, true).unwrap();
        assert!(preview.dry_run);
        assert_eq!(preview.ids, [second.clone(), first.clone()]);
        assert_eq!(list_trash(&ctx, None).unwrap().entries.len(), 2);
        // An ID that isn't in the trash fails before anything is deleted.
        let ids = [first.clone(), "ds3/missing".to_string()];
        assert!(empty_trash(&ctx, None, Some(&ids), false).is_err());
        assert_eq!(list_trash(&ctx, None).unwrap().entries.len(), 2);

        let deleted = empty_trash(&ctx, None, Some(std::slice::from_ref(&first)), false).unwrap();
        assert_eq!(
            deleted,
            EmptyTrashResult {
                dry_run: false,
                ids: vec![first]
            }
        );
        assert_eq!(empty_trash(&ctx, None, None, false).unwrap().ids, [second]);
        assert!(list_trash(&ctx, None).unwrap().entries.is_empty());
    }

    fn location_of(ctx: &Context, id: &str) -> Option<String> {
        show_snapshot(ctx, id).unwrap().snapshot.location
    }

    #[test]
    fn locations_can_be_set_cleared_and_multi_set() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let a = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"second").unwrap();
        let b = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"third").unwrap();
        let c = backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                location: Some("  High Wall of Lothric  ".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();

        // Backup trims the location.
        assert_eq!(
            location_of(&ctx, &c).as_deref(),
            Some("High Wall of Lothric")
        );

        // Single set trims and preserves integrity.
        let set_one = set_location(&ctx, &[&a], Some("  Anor Londo \t")).unwrap();
        assert_eq!(set_one.location.as_deref(), Some("Anor Londo"));
        assert_eq!(set_one.snapshots.len(), 1);
        assert_eq!(set_one.snapshots[0].location.as_deref(), Some("Anor Londo"));
        let shown = show_snapshot(&ctx, &a).unwrap();
        assert_eq!(shown.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(
            shown.metadata.unwrap().location.as_deref(),
            Some("Anor Londo")
        );

        // Clear via None and via whitespace-only string.
        let cleared = set_location(&ctx, &[&a], None).unwrap();
        assert_eq!(cleared.location, None);
        assert_eq!(cleared.snapshots[0].location, None);

        set_location(&ctx, &[&a], Some("Firelink Shrine")).unwrap();
        let cleared_blank = set_location(&ctx, &[&a], Some("   ")).unwrap();
        assert_eq!(cleared_blank.location, None);
        assert_eq!(location_of(&ctx, &a), None);

        // Multi-set sets every given snapshot in one operation.
        let multi = set_location(&ctx, &[&a, &b], Some("  Irithyll  ")).unwrap();
        assert_eq!(multi.location.as_deref(), Some("Irithyll"));
        assert_eq!(multi.snapshots.len(), 2);
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("Irithyll"));
        assert_eq!(location_of(&ctx, &b).as_deref(), Some("Irithyll"));
        assert_eq!(
            show_snapshot(&ctx, &b).unwrap().snapshot.integrity,
            SnapshotIntegrity::Verified
        );

        // Validation fails before writing any snapshot (empty, missing, cross-game).
        assert!(set_location::<&str>(&ctx, &[], Some("Nowhere")).is_err());
        assert!(set_location(&ctx, &[a.as_str(), "ds3/missing"], Some("Untouched")).is_err());
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("Irithyll"));
        assert!(
            set_location(
                &ctx,
                &[a.as_str(), "elden-ring/20261213T000000.000Z"],
                Some("X")
            )
            .is_err()
        );
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("Irithyll"));
    }

    #[test]
    fn locations_list_and_rename_across_game_including_trash() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let first = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"two").unwrap();
        let second = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"three").unwrap();
        let third = backup(&fixture).snapshot_id.unwrap();
        fs::write(fixture.save_file(), b"four").unwrap();
        let trashed = backup(&fixture).snapshot_id.unwrap();

        // First spelling seen (creation order) is kept when grouping case-insensitively.
        set_location(&ctx, &[&first], Some("Altus Plateau")).unwrap();
        set_location(&ctx, &[&second], Some("Stormhill")).unwrap();
        set_location(&ctx, &[&third], Some("altus plateau")).unwrap();
        set_location(&ctx, &[&trashed], Some("ALTUS PLATEAU")).unwrap();
        delete_snapshot(&ctx, &trashed).unwrap();

        // Live listing excludes Trash, groups case-insensitively, keeps first spelling.
        let listed = list_locations(&ctx, "ds3").unwrap();
        assert_eq!(
            listed.locations,
            vec![
                LocationInfo {
                    name: "Altus Plateau".into(),
                    snapshot_count: 2,
                },
                LocationInfo {
                    name: "Stormhill".into(),
                    snapshot_count: 1,
                },
            ]
        );
        // The pure helper over `list_snapshots` agrees with `list_locations`.
        let all = list_snapshots(&ctx, Some("ds3"), &SnapshotFilter::All).unwrap();
        assert_eq!(locations::summarize(&all.snapshots), listed.locations);

        // Filtering by location cuts across folders and ignores case/spaces.
        move_snapshot(&ctx, &first, Some("Bosses")).unwrap();
        let at_altus = ids_matching(&ctx, SnapshotFilter::Location(" altus plateau ".into()));
        assert_eq!(at_altus, [third.clone(), first.clone()]);

        // Rename updates every matching snapshot in the game, including Trash.
        let renamed = rename_location(&ctx, "ds3", "altus plateau", "  Leyndell  ").unwrap();
        assert_eq!(
            renamed,
            RenameLocationResult {
                location: "Leyndell".into(),
                updated: 3,
            }
        );
        assert_eq!(location_of(&ctx, &first).as_deref(), Some("Leyndell"));
        assert_eq!(location_of(&ctx, &third).as_deref(), Some("Leyndell"));
        // Trashed snapshot was renamed too, and keeps Verified integrity when restored.
        let trash = list_trash(&ctx, Some("ds3")).unwrap();
        assert_eq!(
            trash.entries[0].summary.location.as_deref(),
            Some("Leyndell")
        );
        let restored = restore_from_trash(&ctx, &trashed).unwrap();
        assert_eq!(restored.location.as_deref(), Some("Leyndell"));
        assert_eq!(
            show_snapshot(&ctx, &trashed).unwrap().snapshot.integrity,
            SnapshotIntegrity::Verified
        );

        // Case-only rename updates to the requested spelling.
        let recased = rename_location(&ctx, "ds3", "stormhill", "STORMHILL").unwrap();
        assert_eq!(
            recased,
            RenameLocationResult {
                location: "STORMHILL".into(),
                updated: 1,
            }
        );
        assert_eq!(location_of(&ctx, &second).as_deref(), Some("STORMHILL"));

        // Renaming onto another existing location merges and keeps its first spelling.
        let merged = rename_location(&ctx, "ds3", "stormhill", "leyndell").unwrap();
        assert_eq!(
            merged,
            RenameLocationResult {
                location: "Leyndell".into(),
                updated: 1,
            }
        );
        assert_eq!(
            list_locations(&ctx, "ds3").unwrap().locations,
            vec![LocationInfo {
                name: "Leyndell".into(),
                snapshot_count: 4,
            }]
        );

        // Empty or unknown locations fail.
        assert!(rename_location(&ctx, "ds3", "", "X").is_err());
        assert!(rename_location(&ctx, "ds3", "Leyndell", "   ").is_err());
        assert!(rename_location(&ctx, "ds3", "Missing", "X").is_err());
    }

    #[test]
    fn game_snapshots_is_the_four_listings_in_one_pass() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        create_folder(&ctx, "ds3", "Empty").unwrap();
        backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                folder: Some("Bosses".into()),
                ..Default::default()
            },
        )
        .unwrap();
        quicksave_with(&fixture, b"one");
        let trashed = quicksave_with(&fixture, b"two");
        delete_snapshot(&ctx, &trashed).unwrap();
        backup(&fixture);

        let all = game_snapshots(&ctx, "ds3").unwrap();
        fn json(value: impl serde::Serialize) -> serde_json::Value {
            serde_json::to_value(value).unwrap()
        }
        assert_eq!(
            json(&all.snapshots),
            json(
                &list_snapshots(&ctx, Some("ds3"), &SnapshotFilter::All)
                    .unwrap()
                    .snapshots
            )
        );
        assert_eq!(json(&all.quick), json(quick_slots(&ctx, "ds3").unwrap()));
        assert_eq!(json(&all.folders), json(list_folders(&ctx, "ds3").unwrap()));
        assert_eq!(
            json(&all.trash),
            json(&list_trash(&ctx, Some("ds3")).unwrap().entries)
        );
        assert_eq!(all.snapshots.len(), 3);
        assert_eq!(all.folders.unfiled_count, 2);
        assert_eq!(all.trash[0].summary.id, trashed);

        // An unreadable quick slot hides none of the others.
        fs::write(fixture.backup_root.join("ds3/quick.json"), b"{").unwrap();
        let corrupt = game_snapshots(&ctx, "ds3").unwrap();
        assert!(corrupt.quick.problem.is_some());
        assert_eq!(json(&corrupt.snapshots), json(&all.snapshots));
        assert_eq!(json(&corrupt.folders), json(&all.folders));
        assert_eq!(json(&corrupt.trash), json(&all.trash));
    }

    #[test]
    fn metadata_edits_keep_the_archive_verified_and_the_save_matching() {
        // Labels, folders, locations and attempt counts live in
        // metadata.json. None may touch the payload, or the file list that
        // auto-backups and safety snapshots compare to skip duplicates.
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let id = quicksave_with(&fixture, b"checkpoint");
        label_snapshot(&ctx, &id, Some("Margit")).unwrap();
        move_snapshot(&ctx, &id, Some("Bosses")).unwrap();
        set_location(&ctx, &[&id], Some("Stormhill")).unwrap();
        quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        set_snapshot_attempts(&ctx, &id, 5).unwrap();

        let shown = show_snapshot(&ctx, &id).unwrap().snapshot;
        assert_eq!(shown.integrity, SnapshotIntegrity::Verified);
        assert_eq!(
            (shown.label.as_deref(), shown.folder.as_deref()),
            (Some("Margit"), Some("Bosses"))
        );
        assert_eq!(
            (shown.location.as_deref(), shown.attempts),
            (Some("Stormhill"), 5)
        );
        let auto = auto_backup(
            &ctx,
            &AutoBackupRequest {
                game_slug: "ds3".into(),
                steam_id64: None,
            },
        )
        .unwrap();
        assert_eq!(auto.unchanged_since.as_deref(), Some(id.as_str()));
        let restored = restore_game(&ctx, &restore_request(&id), false).unwrap();
        assert!(restored.safety_backup.is_none());
        assert_eq!(restored.current_save_matches.as_deref(), Some(id.as_str()));
    }

    #[test]
    fn quickload_counts_an_attempt_on_what_it_restored_only_when_it_works() {
        let fixture = Fixture::ds3();
        let second_file = fixture.save_dir.join("DS30001.sl2");
        fs::write(&second_file, b"second").unwrap();
        let manual = backup(&fixture).snapshot_id.unwrap();
        let id = quicksave_with(&fixture, b"before boss");
        let attempts = |id: &str| show_snapshot(&fixture.ctx(), id).unwrap().snapshot.attempts;
        assert_eq!(attempts(&id), 0);

        fs::write(fixture.save_file(), b"died").unwrap();
        let loaded = quickload(&fixture.ctx(), &QuickRequest::new("ds3")).unwrap();
        assert_eq!(loaded.attempts, 1);
        assert_eq!(loaded.restore.plan.snapshot.attempts, 1);
        assert_eq!(attempts(&id), 1);

        // A restore isn't an attempt.
        fs::write(fixture.save_file(), b"died again").unwrap();
        restore_game(&fixture.ctx(), &restore_request(&id), false).unwrap();
        assert_eq!(attempts(&id), 1);

        // Nor is a quickload that fails while applying the save.
        fs::remove_file(&second_file).unwrap();
        fs::create_dir_all(second_file.join("blocker")).unwrap();
        assert!(quickload(&fixture.ctx(), &QuickRequest::new("ds3")).is_err());
        assert_eq!(attempts(&id), 1);
        fs::remove_dir_all(&second_file).unwrap();

        // The count goes to whatever the quick slot holds.
        select_quick(
            &fixture.ctx(),
            "ds3",
            &QuickSelection::Snapshot(manual.clone()),
        )
        .unwrap();
        quickload(&fixture.ctx(), &QuickRequest::new("ds3")).unwrap();
        assert_eq!((attempts(&manual), attempts(&id)), (1, 1));
    }

    #[test]
    fn attempts_can_be_set_and_quickloads_count_on_from_there() {
        let fixture = Fixture::ds3();
        let id = quicksave_with(&fixture, b"before boss");

        assert_eq!(
            set_snapshot_attempts(&fixture.ctx(), &id, 7)
                .unwrap()
                .attempts,
            7
        );
        assert_eq!(
            quickload(&fixture.ctx(), &QuickRequest::new("ds3"))
                .unwrap()
                .attempts,
            8
        );
        assert_eq!(
            set_snapshot_attempts(&fixture.ctx(), &id, 0)
                .unwrap()
                .attempts,
            0
        );

        assert!(set_snapshot_attempts(&fixture.ctx(), "ds3/missing", 0).is_err());
        let dir =
            camino::Utf8PathBuf::from(show_snapshot(&fixture.ctx(), &id).unwrap().snapshot.dir);
        fs::remove_file(dir.join(METADATA_FILE)).unwrap();
        assert!(set_snapshot_attempts(&fixture.ctx(), &id, 0).is_err());
    }
}
