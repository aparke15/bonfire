//! Core calls the window makes, each on a short-lived thread so the UI never
//! blocks. Every response carries what it was for, so the window can drop
//! answers to questions it no longer asks (another game selected, etc.).
//! Jobs use the hub's [`Context`]; a refresh rebuilds it.

use crate::{Shared, hub::Hub};
use savecore::{
    Context, api, locations,
    types::{
        BackupRequest, BackupResult, CharactersRequest, CharactersResult, CopyCharacterRequest,
        CopyCharacterResult, DetectGamesResult, EffectiveSettingsResult, GameSnapshotsResult,
        QuickSelection, QuickSlotsResult, RestorePlanResult, RestoreRequest, RestoreResult,
        ShowSnapshotResult, SnapshotFilter, SnapshotSummary,
    },
};
use std::sync::mpsc::{self, Receiver, Sender};

/// Exactly what a restore plan was computed for. The restore button only
/// runs a restore with the same key, so what you confirm is what you saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanKey {
    pub game: String,
    pub snapshot: String,
    pub allow_while_running: bool,
}

impl PlanKey {
    fn request(&self) -> RestoreRequest {
        RestoreRequest {
            game_slug: self.game.clone(),
            snapshot: self.snapshot.clone(),
            steam_id64: None,
            allow_while_running: self.allow_while_running,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Job {
    /// Rebuilds the hub's context (rereading settings and manifests and
    /// rediscovering Steam), then detects games.
    Refresh,
    /// Detects games with the hub's context as it is, giving the same answer
    /// as [`Job::Refresh`]: a window's first refresh at startup, just after
    /// the hub built that context.
    Detect,
    Snapshots {
        game: String,
        request: u64,
    },
    /// Reads a snapshot's metadata, and with `verify` hashes its archive.
    /// `request` is the selection it was asked for, so answers for an older
    /// one can be dropped.
    Details {
        id: String,
        request: u64,
        verify: bool,
    },
    Backup {
        game: String,
        label: String,
        folder: Option<String>,
        location: Option<String>,
    },
    Organize {
        game: String,
        action: Organize,
    },
    /// Reads character slots; `live` says which side of the Characters tab
    /// asked (the live save, or the source picker).
    Characters {
        live: bool,
        game: String,
        snapshot: Option<String>,
        file: Option<String>,
        /// The Steam account was just changed, and the hub may not have
        /// reloaded its context yet.
        account_changed: bool,
    },
    CopyCharacter(CopyCharacterRequest),
    /// Plans a restore. `request` is the Restore dialog's plan it answers,
    /// so a plan made before the dialog changed (or closed) is dropped.
    Plan {
        key: PlanKey,
        request: u64,
    },
    Restore(PlanKey),
    Label {
        id: String,
        label: String,
    },
    SetAttempts {
        id: String,
        attempts: u32,
    },
    SelectQuick {
        game: String,
        selection: QuickSelection,
    },
}

/// Changes to how a game's snapshots are filed, and the trash.
#[derive(Debug, Clone, PartialEq)]
pub enum Organize {
    CreateFolder {
        name: String,
    },
    RenameFolder {
        from: String,
        to: String,
    },
    RemoveFolder {
        name: String,
    },
    /// Moves every snapshot in `ids` to one folder.
    Move {
        ids: Vec<String>,
        folder: Option<String>,
    },
    /// Moves each snapshot back to its individual prior folder (for Undo).
    MoveMany {
        moves: Vec<(String, Option<String>)>,
    },
    Delete {
        ids: Vec<String>,
    },
    RestoreFromTrash {
        ids: Vec<String>,
        /// If set, re-select this snapshot as the quick slot once restored.
        restore_quick_slot: Option<String>,
    },
    /// Permanently deletes these trashed snapshots, or (`None`) the game's
    /// whole trash.
    DeleteForever {
        ids: Option<Vec<String>>,
    },
    /// Sets each snapshot's location (`None` clears it).
    SetLocation {
        /// `(snapshot_id, location)`.
        changes: Vec<(String, Option<String>)>,
        /// `(snapshot_id, location before)`, for the Undo toast. Empty when
        /// this is itself an Undo, which offers no Undo of its own.
        previous: Vec<(String, Option<String>)>,
    },
    /// Renames a location on every snapshot of the game (Trash included).
    RenameLocation {
        from: String,
        to: String,
        /// This is an Undo, which offers no Undo of its own.
        undo: bool,
    },
}

#[derive(Debug)]
pub enum Organized {
    Folder {
        /// The folder to select, or All snapshots if the folder was removed.
        selected_folder: Option<String>,
        message: String,
    },
    Moved {
        ids: Vec<String>,
        /// Canonical target folder returned by the core (`None` = Unfiled).
        folder: Option<String>,
        message: String,
    },
    MovedBack {
        moves: Vec<(String, Option<String>)>,
        /// `Some(folder)` when every snapshot returned to the same folder
        /// (`None` inside means Unfiled); `None` when they went to mixed folders.
        uniform_folder: Option<Option<String>>,
        message: String,
    },
    Deleted {
        ids: Vec<String>,
        /// The deleted snapshot ID that was the confirmed quick slot, if any.
        deleted_quick_slot: Option<String>,
        /// Confirmed quick slot state after deletion, when the quick slot was deleted.
        quick_after: Option<QuickSlotsResult>,
        message: String,
    },
    RestoredFromTrash {
        restored: Vec<SnapshotSummary>,
        /// Re-select this snapshot as the quick slot once restored.
        restore_quick_slot: Option<String>,
        message: String,
    },
    Snapshot(String),
    LocationSet {
        /// What was asked for: `(snapshot_id, location)`.
        changes: Vec<(String, Option<String>)>,
        /// `(snapshot_id, location before)`; empty for an Undo.
        previous: Vec<(String, Option<String>)>,
        message: String,
    },
    LocationRenamed {
        /// The old name, as the navigator showed it.
        from: String,
        /// The name as stored after the rename (a merge keeps the existing
        /// location's spelling).
        to: String,
        /// When the rename merged into another location: the live snapshots
        /// that were at `from`, with their exact previous value, so Undo can
        /// put back just those. `None` for a plain rename, undone by renaming
        /// back.
        merged: Option<Vec<(String, Option<String>)>>,
        undo: bool,
        message: String,
    },
}

pub type Outcome<T> = Result<T, String>;

// Sent once per job over a channel; boxing the big results buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Done {
    Refresh(Outcome<(DetectGamesResult, EffectiveSettingsResult)>),
    Snapshots {
        game: String,
        request: u64,
        result: Outcome<GameSnapshotsResult>,
    },
    Details {
        id: String,
        request: u64,
        verify: bool,
        result: Outcome<ShowSnapshotResult>,
    },
    Backup {
        game: String,
        result: Outcome<BackupResult>,
    },
    Organize {
        game: String,
        action: Organize,
        /// What was done, and what stopped it partway, if anything did.
        result: Outcome<(Organized, Option<String>)>,
    },
    Characters {
        live: bool,
        game: String,
        snapshot: Option<String>,
        file: Option<String>,
        result: Outcome<CharactersResult>,
    },
    CopyCharacter {
        game: String,
        result: Outcome<CopyCharacterResult>,
    },
    Plan {
        key: PlanKey,
        request: u64,
        result: Outcome<RestorePlanResult>,
    },
    Restore {
        key: PlanKey,
        result: Outcome<RestoreResult>,
    },
    Label {
        id: String,
        result: Outcome<SnapshotSummary>,
    },
    SetAttempts {
        id: String,
        result: Outcome<SnapshotSummary>,
    },
    SelectQuick {
        game: String,
        selection: QuickSelection,
        result: Outcome<QuickSlotsResult>,
    },
}

impl Job {
    /// Whether the job changes the backup root or the live save, so other
    /// writes should wait for it.
    pub fn writes(&self) -> bool {
        match self {
            Self::Backup { .. }
            | Self::Organize { .. }
            | Self::CopyCharacter(_)
            | Self::Restore(_)
            | Self::Label { .. }
            | Self::SetAttempts { .. }
            | Self::SelectQuick { .. } => true,
            Self::Refresh
            | Self::Detect
            | Self::Snapshots { .. }
            | Self::Details { .. }
            | Self::Characters { .. }
            | Self::Plan { .. } => false,
        }
    }
}

pub struct Jobs {
    /// Each answer says whether its job wrote, for [`Jobs::writing`].
    sender: Sender<(bool, Done)>,
    receiver: Receiver<(bool, Done)>,
    in_flight: usize,
    writing: usize,
    shared: Shared,
    hub: Hub,
}

impl Jobs {
    pub fn new(shared: Shared, hub: Hub) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            in_flight: 0,
            writing: 0,
            shared,
            hub,
        }
    }

    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }

    /// Whether a job that writes is in flight.
    pub fn writing(&self) -> bool {
        self.writing > 0
    }

    pub fn spawn(&mut self, job: Job) {
        let writes = job.writes();
        self.in_flight += 1;
        self.writing += usize::from(writes);
        let sender = self.sender.clone();
        let shared = self.shared.clone();
        let hub = self.hub.clone();
        std::thread::spawn(move || {
            let _ = sender.send((writes, run(job, &hub)));
            shared.wake();
        });
    }

    pub fn finished(&mut self) -> Vec<Done> {
        let done = self.receiver.try_iter().collect::<Vec<_>>();
        self.in_flight -= done.len().min(self.in_flight);
        let wrote = done.iter().filter(|(writes, _)| *writes).count();
        self.writing -= wrote.min(self.writing);
        done.into_iter().map(|(_, done)| done).collect()
    }
}

fn run(job: Job, hub: &Hub) -> Done {
    // A refresh rebuilds the context, so newly installed games appear.
    // Characters must come from (and go to) the account just picked.
    let ctx = match job {
        Job::Refresh => hub.refresh_context(),
        Job::Characters {
            account_changed: true,
            ..
        } => hub.reload_context(),
        _ => hub.context(),
    };
    match job {
        Job::Refresh | Job::Detect => Done::Refresh(ctx.and_then(|ctx| {
            let games = api::detect_games(&ctx).map_err(text)?;
            Ok((games, api::effective_settings(&ctx)))
        })),
        Job::Snapshots { game, request } => Done::Snapshots {
            result: ctx.and_then(|ctx| api::game_snapshots(&ctx, &game).map_err(text)),
            game,
            request,
        },
        Job::Details {
            id,
            request,
            verify,
        } => Done::Details {
            result: ctx.and_then(|ctx| {
                if verify {
                    api::show_snapshot(&ctx, &id)
                } else {
                    api::describe_snapshot(&ctx, &id)
                }
                .map_err(text)
            }),
            id,
            request,
            verify,
        },
        Job::Backup {
            game,
            label,
            folder,
            location,
        } => Done::Backup {
            result: ctx.and_then(|ctx| {
                let request = BackupRequest {
                    game_slug: game.clone(),
                    label: (!label.trim().is_empty()).then(|| label.trim().to_string()),
                    folder,
                    location,
                    ..Default::default()
                };
                api::backup_game(&ctx, &request).map_err(text)
            }),
            game,
        },
        Job::Organize { game, action } => Done::Organize {
            result: ctx.and_then(|ctx| organize(&ctx, &game, &action).map_err(text)),
            game,
            action,
        },
        Job::Characters {
            live,
            game,
            snapshot,
            file,
            account_changed: _,
        } => Done::Characters {
            result: ctx.and_then(|ctx| {
                api::list_characters(
                    &ctx,
                    &CharactersRequest {
                        game_slug: game.clone(),
                        snapshot: snapshot.clone(),
                        file: file.clone(),
                        // The core applies the configured Steam account.
                        steam_id64: None,
                    },
                )
                .map_err(text)
            }),
            live,
            game,
            snapshot,
            file,
        },
        Job::CopyCharacter(request) => Done::CopyCharacter {
            game: request.game_slug.clone(),
            result: ctx.and_then(|ctx| api::copy_character(&ctx, &request).map_err(text)),
        },
        Job::Plan { key, request } => Done::Plan {
            result: ctx.and_then(|ctx| api::plan_restore(&ctx, &key.request()).map_err(text)),
            key,
            request,
        },
        Job::Restore(key) => Done::Restore {
            result: ctx
                .and_then(|ctx| api::restore_game(&ctx, &key.request(), false).map_err(text)),
            key,
        },
        Job::Label { id, label } => Done::Label {
            result: ctx.and_then(|ctx| api::label_snapshot(&ctx, &id, Some(&label)).map_err(text)),
            id,
        },
        Job::SetAttempts { id, attempts } => Done::SetAttempts {
            result: ctx
                .and_then(|ctx| api::set_snapshot_attempts(&ctx, &id, attempts).map_err(text)),
            id,
        },
        Job::SelectQuick { game, selection } => Done::SelectQuick {
            result: ctx.and_then(|ctx| api::select_quick(&ctx, &game, &selection).map_err(text)),
            game,
            selection,
        },
    }
}

/// Does `act` to each of `items` until one fails. When that is the first,
/// nothing was done and it returns the error; after that, it returns what was
/// done and puts the error in `stopped`.
fn each<T, U>(
    items: &[T],
    stopped: &mut Option<String>,
    mut act: impl FnMut(&T) -> anyhow::Result<U>,
) -> anyhow::Result<Vec<U>> {
    let mut done = Vec::with_capacity(items.len());
    for item in items {
        match act(item) {
            Ok(result) => done.push(result),
            Err(error) if done.is_empty() => return Err(error),
            Err(error) => {
                *stopped = Some(format!("stopped partway: {}", text(error)));
                break;
            }
        }
    }
    Ok(done)
}

/// Does `action`. Returns what was done, and what stopped it when only some
/// of its snapshots were changed.
fn organize(
    ctx: &Context,
    game: &str,
    action: &Organize,
) -> anyhow::Result<(Organized, Option<String>)> {
    let mut stopped = None;
    let organized = match action {
        Organize::CreateFolder { name } => {
            let name = api::create_folder(ctx, game, name)?.folder;
            Organized::Folder {
                message: format!("Created \"{name}\""),
                selected_folder: Some(name),
            }
        }
        Organize::RenameFolder { from, to } => {
            let name = api::rename_folder(ctx, game, from, to)?.folder;
            Organized::Folder {
                message: format!("Renamed folder \"{from}\" to \"{name}\""),
                selected_folder: Some(name),
            }
        }
        Organize::RemoveFolder { name } => {
            let unfiled = api::remove_folder(ctx, game, name)?.unfiled;
            let unit = if unfiled == 1 {
                "snapshot"
            } else {
                "snapshots"
            };
            Organized::Folder {
                message: format!("Removed folder \"{name}\" and unfiled {unfiled} {unit}"),
                selected_folder: None,
            }
        }
        Organize::Move { ids, folder } => {
            let mut target = folder.clone();
            let moved = each(ids, &mut stopped, |id| {
                target = api::move_snapshot(ctx, id, folder.as_deref())?.folder;
                Ok(id.clone())
            })?;
            let message = match (moved.as_slice(), &target) {
                ([id], Some(folder)) => format!("Moved {id} to \"{folder}\""),
                ([id], None) => format!("{id} is no longer in a folder"),
                (ids, Some(folder)) => format!("Moved {} snapshots to \"{folder}\"", ids.len()),
                (ids, None) => format!("Moved {} snapshots to Unfiled", ids.len()),
            };
            Organized::Moved {
                ids: moved,
                folder: target,
                message,
            }
        }
        Organize::MoveMany { moves } => {
            let moved = each(moves, &mut stopped, |(id, folder)| {
                let summary = api::move_snapshot(ctx, id, folder.as_deref())?;
                Ok((id.clone(), summary.folder))
            })?;
            let uniform_folder = match moved.as_slice() {
                [(_, first), rest @ ..] if rest.iter().all(|(_, folder)| folder == first) => {
                    Some(first.clone())
                }
                _ => None,
            };
            let count = moved.len();
            let message = match (count, &uniform_folder) {
                (1, Some(Some(folder))) => format!("Moved {} back to \"{folder}\"", moved[0].0),
                (1, Some(None)) => format!("Moved {} back to Unfiled", moved[0].0),
                (_, Some(Some(folder))) => format!("Moved {count} snapshots back to \"{folder}\""),
                (_, Some(None)) => format!("Moved {count} snapshots back to Unfiled"),
                _ => format!("Moved {count} snapshots back"),
            };
            Organized::MovedBack {
                moves: moved,
                uniform_folder,
                message,
            }
        }
        Organize::Delete { ids } => {
            let quick_before = api::quick_slots(ctx, game)
                .ok()
                .and_then(|quick| quick.current);
            let deleted = each(ids, &mut stopped, |id| {
                api::delete_snapshot(ctx, id)?;
                Ok(id.clone())
            })?;
            let deleted_quick_slot =
                quick_before.filter(|current| deleted.iter().any(|id| id == current));
            let quick_after = if deleted_quick_slot.is_some() {
                api::quick_slots(ctx, game).ok()
            } else {
                None
            };
            let message = match deleted.as_slice() {
                [id] => format!("Moved {id} to the trash"),
                ids => format!("Moved {} snapshots to the trash", ids.len()),
            };
            Organized::Deleted {
                ids: deleted,
                deleted_quick_slot,
                quick_after,
                message,
            }
        }
        Organize::RestoreFromTrash {
            ids,
            restore_quick_slot,
        } => {
            let restored = each(ids, &mut stopped, |id| api::restore_from_trash(ctx, id))?;
            let message = match restored.as_slice() {
                [snapshot] => format!("Restored {} from the trash", snapshot.id),
                restored => format!("Restored {} snapshots from the trash", restored.len()),
            };
            let restore_quick_slot = restore_quick_slot
                .clone()
                .filter(|quick| restored.iter().any(|snapshot| snapshot.id == *quick));
            Organized::RestoredFromTrash {
                restored,
                restore_quick_slot,
                message,
            }
        }
        Organize::DeleteForever { ids } => {
            let deleted = api::empty_trash(ctx, Some(game), ids.as_deref(), false)?;
            Organized::Snapshot(format!(
                "Deleted {} snapshot(s) for good",
                deleted.ids.len()
            ))
        }
        Organize::SetLocation { changes, previous } => {
            // One core call per distinct value, so a multi-selection is one
            // write and an Undo restores each snapshot's own value.
            let mut groups: Vec<(Option<String>, Vec<&str>)> = Vec::new();
            for (id, location) in changes {
                let location = locations::normalize(location.as_deref());
                match groups.iter_mut().find(|(value, _)| *value == location) {
                    Some((_, ids)) => ids.push(id),
                    None => groups.push((location, vec![id])),
                }
            }
            let set = each(&groups, &mut stopped, |(location, ids)| {
                api::set_location(ctx, ids.as_slice(), location.as_deref())?;
                Ok(ids.clone())
            })?;
            groups.truncate(set.len());
            let set = set.concat();
            let of_set = |values: &[(String, Option<String>)]| {
                let mut values = values.to_vec();
                values.retain(|(id, _)| set.contains(&id.as_str()));
                values
            };
            let (changes, previous) = (of_set(changes), of_set(previous));
            let message = match (changes.as_slice(), groups.as_slice()) {
                ([(id, _)], [(Some(location), _)]) => {
                    format!("Set the location of {id} to \"{location}\"")
                }
                ([(id, _)], _) => format!("Cleared the location of {id}"),
                (_, [(Some(location), _)]) => {
                    format!(
                        "Set the location of {} snapshots to \"{location}\"",
                        changes.len()
                    )
                }
                (_, [(None, _)]) => format!("Cleared the location of {} snapshots", changes.len()),
                _ => format!("Restored the locations of {} snapshots", changes.len()),
            };
            Organized::LocationSet {
                changes,
                previous,
                message,
            }
        }
        Organize::RenameLocation { from, to, undo } => {
            let live = api::list_snapshots(ctx, Some(game), &SnapshotFilter::All)?.snapshots;
            let at_from = |snapshot: &&SnapshotSummary| {
                snapshot
                    .location
                    .as_deref()
                    .is_some_and(|location| locations::same_name(location, from))
            };
            let shown = locations::summarize(&live)
                .into_iter()
                .map(|info| info.name)
                .find(|name| locations::same_name(name, from))
                .unwrap_or_else(|| from.trim().to_owned());
            // Merging into another location can't be undone by renaming back,
            // which would take that location's own snapshots too.
            let merges = !locations::same_name(from, to) && {
                let trash = api::list_trash(ctx, Some(game))?.entries;
                live.iter()
                    .chain(trash.iter().map(|entry| &entry.summary))
                    .filter_map(|snapshot| snapshot.location.as_deref())
                    .any(|location| locations::same_name(location, to))
            };
            let merged = merges.then(|| {
                live.iter()
                    .filter(at_from)
                    .map(|snapshot| (snapshot.id.clone(), snapshot.location.clone()))
                    .collect()
            });
            let renamed = api::rename_location(ctx, game, from, to)?;
            let message = if merges {
                format!(
                    "Merged location \"{shown}\" into \"{}\" ({} snapshot(s))",
                    renamed.location, renamed.updated
                )
            } else {
                format!(
                    "Renamed location \"{shown}\" to \"{}\" ({} snapshot(s))",
                    renamed.location, renamed.updated
                )
            };
            Organized::LocationRenamed {
                from: shown,
                to: renamed.location,
                merged,
                undo: *undo,
                message,
            }
        }
    };
    Ok((organized, stopped))
}

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{
        test_support::{Fixture, app_manifest},
        types::QuickRequest,
    };

    fn backup(ctx: &Context) -> String {
        let request = BackupRequest {
            game_slug: "ds3".into(),
            ..Default::default()
        };
        api::backup_game(ctx, &request)
            .unwrap()
            .snapshot_id
            .unwrap()
    }

    fn quicksave(ctx: &Context) -> String {
        let result = api::quicksave(ctx, &QuickRequest::new("ds3")).unwrap();
        result.backup.snapshot_id.unwrap()
    }

    /// Runs an action that nothing stops partway.
    fn organize(ctx: &Context, game: &str, action: &Organize) -> anyhow::Result<Organized> {
        let (organized, stopped) = super::organize(ctx, game, action)?;
        assert_eq!(stopped, None);
        Ok(organized)
    }

    #[test]
    fn only_refresh_rebuilds_the_context() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let fixture = Arc::new(Fixture::ds3());
        let loads = Arc::new(AtomicUsize::new(0));
        let loader: crate::hub::ContextLoader = {
            let (fixture, loads) = (fixture.clone(), loads.clone());
            Box::new(move || {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(fixture.ctx())
            })
        };
        let hub = Hub::start(Default::default(), None, Ok(fixture.ctx()), loader);
        let slugs = |done: Done| {
            let Done::Refresh(Ok((games, _))) = done else {
                panic!("expected detected games");
            };
            games
                .games
                .into_iter()
                .map(|game| game.slug)
                .collect::<Vec<_>>()
        };
        // Installed after the hub built its context.
        std::fs::write(
            fixture.steam_root.join("steamapps/appmanifest_1245620.acf"),
            app_manifest(1245620, "ELDEN RING"),
        )
        .unwrap();

        let detected = slugs(run(Job::Detect, &hub));
        let refreshed = slugs(run(Job::Refresh, &hub));
        hub.shutdown();

        assert_eq!(detected, ["ds3"]);
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(refreshed.contains(&"ds3".to_string()), "{refreshed:?}");
        assert!(
            refreshed.contains(&"elden-ring".to_string()),
            "{refreshed:?}"
        );
    }

    #[test]
    fn folder_jobs_return_the_canonical_selection() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        api::create_folder(&ctx, "ds3", "Bosses").unwrap();
        api::create_folder(&ctx, "ds3", "Co-op").unwrap();
        for action in [
            Organize::CreateFolder {
                name: " bosses ".into(),
            },
            Organize::RenameFolder {
                from: "Co-op".into(),
                to: "BOSSES".into(),
            },
        ] {
            assert!(matches!(
                organize(&ctx, "ds3", &action).unwrap(),
                Organized::Folder { selected_folder: Some(folder), .. } if folder == "Bosses"
            ));
        }
        let remove = Organize::RemoveFolder {
            name: "Bosses".into(),
        };
        assert!(matches!(
            organize(&ctx, "ds3", &remove).unwrap(),
            Organized::Folder {
                selected_folder: None,
                ..
            }
        ));
    }

    #[test]
    fn deleting_the_quick_slot_reports_the_fallback_and_undo_restores_it() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let older = quicksave(&ctx);
        let newer = quicksave(&ctx);

        // Deleting the current quick slot falls back to the older quicksave.
        let Organized::Deleted {
            ids,
            deleted_quick_slot,
            quick_after,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::Delete {
                ids: vec![newer.clone()],
            },
        )
        .unwrap()
        else {
            panic!("expected Deleted");
        };
        assert_eq!(ids, vec![newer.clone()]);
        assert_eq!(deleted_quick_slot.as_deref(), Some(newer.as_str()));
        assert_eq!(
            quick_after.as_ref().and_then(|q| q.current.as_deref()),
            Some(older.as_str())
        );

        // Undo restores from Trash and then selects the restored snapshot as the quick slot.
        let Organized::RestoredFromTrash {
            restored,
            restore_quick_slot,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::RestoreFromTrash {
                ids: vec![newer.clone()],
                restore_quick_slot: Some(newer.clone()),
            },
        )
        .unwrap()
        else {
            panic!("expected RestoredFromTrash");
        };
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, newer);
        assert_eq!(restore_quick_slot.as_deref(), Some(newer.as_str()));
        let after_undo =
            api::select_quick(&ctx, "ds3", &QuickSelection::Snapshot(newer.clone())).unwrap();
        assert_eq!(after_undo.current.as_deref(), Some(newer.as_str()));

        // Multi-deleting both leaves no quick slot left.
        let Organized::Deleted {
            ids,
            deleted_quick_slot,
            quick_after,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::Delete {
                ids: vec![older.clone(), newer.clone()],
            },
        )
        .unwrap()
        else {
            panic!("expected Deleted");
        };
        assert_eq!(ids, vec![older, newer.clone()]);
        assert_eq!(deleted_quick_slot.as_deref(), Some(newer.as_str()));
        assert_eq!(
            quick_after.as_ref().and_then(|q| q.current.as_deref()),
            None
        );
    }

    #[test]
    fn move_all_files_every_snapshot_in_one_folder() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let a = backup(&ctx);
        let b = backup(&ctx);
        api::create_folder(&ctx, "ds3", "Bosses").unwrap();
        let Organized::Moved { ids, folder, .. } = organize(
            &ctx,
            "ds3",
            &Organize::Move {
                ids: vec![a.clone(), b.clone()],
                folder: Some("bosses".into()),
            },
        )
        .unwrap() else {
            panic!("expected Moved");
        };
        assert_eq!(ids, vec![a.clone(), b.clone()]);
        assert_eq!(
            folder.as_deref(),
            Some("Bosses"),
            "the folder's own spelling"
        );
        for id in [&a, &b] {
            assert_eq!(
                api::show_snapshot(&ctx, id)
                    .unwrap()
                    .snapshot
                    .folder
                    .as_deref(),
                Some("Bosses")
            );
        }
    }

    #[test]
    fn a_change_stopped_partway_returns_what_it_did() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let [a, gone, c] = [backup(&ctx), backup(&ctx), backup(&ctx)];
        let all = vec![a.clone(), gone.clone(), c.clone()];
        api::delete_snapshot(&ctx, &gone).unwrap();
        api::empty_trash(&ctx, None, None, false).unwrap();
        let partway = |action| {
            let (organized, stopped) = super::organize(&ctx, "ds3", &action).unwrap();
            let stopped = stopped.unwrap();
            assert!(stopped.starts_with("stopped partway: "), "{stopped}");
            organized
        };

        let Organized::Moved { ids, .. } = partway(Organize::Move {
            ids: all.clone(),
            folder: Some("Bosses".into()),
        }) else {
            panic!("expected Moved");
        };
        assert_eq!(ids, [a.as_str()]);

        let unfile = all.iter().map(|id| (id.clone(), None)).collect();
        let Organized::MovedBack { moves, message, .. } =
            partway(Organize::MoveMany { moves: unfile })
        else {
            panic!("expected MovedBack");
        };
        assert_eq!(moves, [(a.clone(), None)]);
        assert_eq!(message, format!("Moved {a} back to Unfiled"));

        let changes = [(&a, "Irithyll"), (&gone, "Lothric"), (&c, "Irithyll")];
        let changes = changes.map(|(id, location)| (id.clone(), Some(location.into())));
        let Organized::LocationSet { changes, .. } = partway(Organize::SetLocation {
            changes: changes.to_vec(),
            previous: Vec::new(),
        }) else {
            panic!("expected LocationSet");
        };
        let changed: Vec<&String> = changes.iter().map(|(id, _)| id).collect();
        assert_eq!(changed, [&a, &c]);

        let Organized::Deleted { ids, .. } = partway(Organize::Delete { ids: all.clone() }) else {
            panic!("expected Deleted");
        };
        assert_eq!(ids, [a.as_str()]);

        let Organized::RestoredFromTrash {
            restored,
            restore_quick_slot,
            ..
        } = partway(Organize::RestoreFromTrash {
            ids: all,
            restore_quick_slot: Some(c.clone()),
        })
        else {
            panic!("expected RestoredFromTrash");
        };
        assert_eq!(restored.len(), 1);
        assert_eq!(restore_quick_slot, None, "it isn't back");

        let first_fails = Organize::Delete { ids: vec![gone, c] };
        assert!(super::organize(&ctx, "ds3", &first_fails).is_err());
    }

    #[test]
    fn move_many_restores_each_snapshots_previous_folder() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let a = backup(&ctx);
        let b = backup(&ctx);
        api::move_snapshot(&ctx, &a, Some("Bosses")).unwrap();
        api::move_snapshot(&ctx, &b, Some("Bosses")).unwrap();

        let Organized::MovedBack {
            moves,
            uniform_folder,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::MoveMany {
                moves: vec![(a.clone(), Some("Any%".into())), (b.clone(), None)],
            },
        )
        .unwrap()
        else {
            panic!("expected MovedBack");
        };
        assert_eq!(moves.len(), 2);
        assert_eq!(uniform_folder, None);
        assert_eq!(
            api::show_snapshot(&ctx, &a)
                .unwrap()
                .snapshot
                .folder
                .as_deref(),
            Some("Any%")
        );
        assert_eq!(api::show_snapshot(&ctx, &b).unwrap().snapshot.folder, None);
    }

    #[test]
    fn set_attempts_job_writes_the_given_count() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let id = quicksave(&ctx);
        let job = Job::SetAttempts { id, attempts: 2 };
        assert!(job.writes());

        let (hub, _inbox) = Hub::new(Default::default(), Box::new(move || Ok(ctx.clone())));
        let Done::SetAttempts { result, .. } = run(job, &hub) else {
            panic!("expected SetAttempts");
        };
        assert_eq!(result.unwrap().attempts, 2);
    }

    fn location_of(ctx: &Context, id: &str) -> Option<String> {
        api::show_snapshot(ctx, id).unwrap().snapshot.location
    }

    #[test]
    fn set_location_writes_every_snapshot_and_undo_puts_each_value_back() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let a = backup(&ctx);
        let b = backup(&ctx);
        api::set_location(&ctx, &[&a], Some("Firelink Shrine")).unwrap();

        let previous = vec![
            (a.clone(), Some("Firelink Shrine".into())),
            (b.clone(), None),
        ];
        let set = Organize::SetLocation {
            changes: vec![
                (a.clone(), Some("  Irithyll ".into())),
                (b.clone(), Some("  Irithyll ".into())),
            ],
            previous: previous.clone(),
        };
        assert!(
            Job::Organize {
                game: "ds3".into(),
                action: set.clone(),
            }
            .writes()
        );
        let Organized::LocationSet {
            previous: kept,
            message,
            ..
        } = organize(&ctx, "ds3", &set).unwrap()
        else {
            panic!("expected LocationSet");
        };
        assert_eq!(kept, previous);
        assert_eq!(message, "Set the location of 2 snapshots to \"Irithyll\"");
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("Irithyll"));
        assert_eq!(location_of(&ctx, &b).as_deref(), Some("Irithyll"));

        // Undo: each snapshot gets its own previous value back.
        let Organized::LocationSet {
            previous: none,
            message,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::SetLocation {
                changes: previous,
                previous: Vec::new(),
            },
        )
        .unwrap()
        else {
            panic!("expected LocationSet");
        };
        assert!(none.is_empty());
        assert_eq!(message, "Restored the locations of 2 snapshots");
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("Firelink Shrine"));
        assert_eq!(location_of(&ctx, &b), None);
    }

    #[test]
    fn renaming_a_location_is_undone_by_renaming_back() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let a = backup(&ctx);
        let b = backup(&ctx);
        api::set_location(&ctx, &[&a], Some("High Wall")).unwrap();
        api::set_location(&ctx, &[&b], Some("high wall")).unwrap();

        let Organized::LocationRenamed {
            from,
            to,
            merged,
            undo,
            ..
        } = organize(
            &ctx,
            "ds3",
            &Organize::RenameLocation {
                from: "HIGH WALL".into(),
                to: " Lothric Castle ".into(),
                undo: false,
            },
        )
        .unwrap()
        else {
            panic!("expected LocationRenamed");
        };
        assert_eq!(from, "High Wall", "the spelling the navigator showed");
        assert_eq!(to, "Lothric Castle");
        assert_eq!(merged, None);
        assert!(!undo);
        assert_eq!(location_of(&ctx, &b).as_deref(), Some("Lothric Castle"));

        let Organized::LocationRenamed { undo, .. } = organize(
            &ctx,
            "ds3",
            &Organize::RenameLocation {
                from: to,
                to: from,
                undo: true,
            },
        )
        .unwrap() else {
            panic!("expected LocationRenamed");
        };
        assert!(undo);
        assert_eq!(location_of(&ctx, &a).as_deref(), Some("High Wall"));
        assert_eq!(location_of(&ctx, &b).as_deref(), Some("High Wall"));
    }

    #[test]
    fn merging_locations_remembers_just_the_merged_snapshots() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let merged_one = backup(&ctx);
        let already_there = backup(&ctx);
        api::set_location(&ctx, &[&merged_one], Some("undead settlement")).unwrap();
        api::set_location(&ctx, &[&already_there], Some("Road of Sacrifices")).unwrap();

        let Organized::LocationRenamed { to, merged, .. } = organize(
            &ctx,
            "ds3",
            &Organize::RenameLocation {
                from: "Undead Settlement".into(),
                to: "road of sacrifices".into(),
                undo: false,
            },
        )
        .unwrap() else {
            panic!("expected LocationRenamed");
        };
        assert_eq!(
            to, "Road of Sacrifices",
            "a merge keeps the existing spelling"
        );
        assert_eq!(
            merged,
            Some(vec![(
                merged_one.clone(),
                Some("undead settlement".to_owned())
            )])
        );

        // Undo sets only the merged snapshot back.
        organize(
            &ctx,
            "ds3",
            &Organize::SetLocation {
                changes: merged.unwrap(),
                previous: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(
            location_of(&ctx, &merged_one).as_deref(),
            Some("undead settlement")
        );
        assert_eq!(
            location_of(&ctx, &already_there).as_deref(),
            Some("Road of Sacrifices")
        );
    }
}
