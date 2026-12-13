//! Core calls the window makes, each on a short-lived thread so the UI never
//! blocks. Every response carries what it was for, so the window can drop
//! answers to questions it no longer asks (another game selected, etc.).
//! Jobs use the hub's [`Context`]; a refresh rebuilds it.

use crate::{Shared, hub::Hub};
use savecore::{
    Context, api,
    types::{
        BackupRequest, BackupResult, CharactersRequest, CharactersResult, CopyCharacterRequest,
        CopyCharacterResult, DetectGamesResult, EffectiveSettingsResult, ListFoldersResult,
        QuickSelection, QuickSlotsResult, RestorePlanResult, RestoreRequest, RestoreResult,
        ShowSnapshotResult, SnapshotFilter, SnapshotSummary, TrashEntry,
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
    Refresh,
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
#[derive(Debug, Clone)]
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
    Move {
        id: String,
        folder: Option<String>,
    },
    /// Moves every snapshot in `ids` to one folder (a multi-selection).
    MoveAll {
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
}

impl Organize {
    pub fn changes_folders(&self) -> bool {
        matches!(
            self,
            Self::CreateFolder { .. } | Self::RenameFolder { .. } | Self::RemoveFolder { .. }
        )
    }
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
}

/// Everything the snapshot browser shows for one game.
#[derive(Debug)]
pub struct GameSnapshots {
    pub snapshots: Vec<SnapshotSummary>,
    pub quick: QuickSlotsResult,
    pub folders: ListFoldersResult,
    pub trash: Vec<TrashEntry>,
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
        result: Outcome<GameSnapshots>,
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
        result: Outcome<Organized>,
    },
    Characters {
        live: bool,
        game: String,
        snapshot: Option<String>,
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
        Job::Refresh
        | Job::Characters {
            account_changed: true,
            ..
        } => hub.reload_context(),
        _ => hub.context(),
    };
    match job {
        Job::Refresh => Done::Refresh(ctx.and_then(|ctx| {
            let games = api::detect_games(&ctx).map_err(text)?;
            Ok((games, api::effective_settings(&ctx)))
        })),
        Job::Snapshots { game, request } => Done::Snapshots {
            result: ctx.and_then(|ctx| {
                let snapshots = api::list_snapshots(&ctx, Some(&game), &SnapshotFilter::All)
                    .map_err(text)?
                    .snapshots;
                let quick = api::quick_slots(&ctx, &game).map_err(text)?;
                let folders = api::list_folders(&ctx, &game).map_err(text)?;
                let trash = api::list_trash(&ctx, Some(&game)).map_err(text)?.entries;
                Ok(GameSnapshots {
                    snapshots,
                    quick,
                    folders,
                    trash,
                })
            }),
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
                        file,
                        // The core applies the configured Steam account.
                        steam_id64: None,
                    },
                )
                .map_err(text)
            }),
            live,
            game,
            snapshot,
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
            result: ctx.and_then(|ctx| {
                let label = label.trim();
                api::label_snapshot(&ctx, &id, (!label.is_empty()).then_some(label)).map_err(text)
            }),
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

fn organize(ctx: &Context, game: &str, action: &Organize) -> anyhow::Result<Organized> {
    Ok(match action {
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
        Organize::Move { id, folder } => {
            let summary = api::move_snapshot(ctx, id, folder.as_deref())?;
            let message = match &summary.folder {
                Some(folder) => format!("Moved {id} to \"{folder}\""),
                None => format!("{id} is no longer in a folder"),
            };
            Organized::Moved {
                ids: vec![id.clone()],
                folder: summary.folder,
                message,
            }
        }
        Organize::MoveAll { ids, folder } => {
            let mut moved = Vec::with_capacity(ids.len());
            let mut target = folder.clone();
            for id in ids {
                target = api::move_snapshot(ctx, id, folder.as_deref())?.folder;
                moved.push(id.clone());
            }
            let message = match &target {
                Some(folder) => format!("Moved {} snapshots to \"{folder}\"", moved.len()),
                None => format!("Moved {} snapshots to Unfiled", moved.len()),
            };
            Organized::Moved {
                ids: moved,
                folder: target,
                message,
            }
        }
        Organize::MoveMany { moves } => {
            let mut moved = Vec::with_capacity(moves.len());
            let mut first_folder: Option<Option<String>> = None;
            let mut same_folder = true;
            for (id, folder) in moves {
                let summary = api::move_snapshot(ctx, id, folder.as_deref())?;
                match &first_folder {
                    None => first_folder = Some(summary.folder.clone()),
                    Some(first) if *first != summary.folder => same_folder = false,
                    Some(_) => {}
                }
                moved.push((id.clone(), summary.folder));
            }
            let uniform_folder = same_folder.then_some(first_folder).flatten();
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
            let mut deleted = Vec::with_capacity(ids.len());
            for id in ids {
                api::delete_snapshot(ctx, id)?;
                deleted.push(id.clone());
            }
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
            let mut restored = Vec::with_capacity(ids.len());
            for id in ids {
                restored.push(api::restore_from_trash(ctx, id)?);
            }
            let message = match ids.as_slice() {
                [id] => format!("Restored {id} from the trash"),
                ids => format!("Restored {} snapshots from the trash", ids.len()),
            };
            Organized::RestoredFromTrash {
                restored,
                restore_quick_slot: restore_quick_slot.clone(),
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
    })
}

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{test_support::Fixture, types::QuickRequest};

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
    fn a_corrupt_quick_slot_does_not_hide_snapshots_folders_or_trash() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let save = || {
            api::quicksave(&ctx, &QuickRequest::new("ds3"))
                .unwrap()
                .backup
                .snapshot_id
                .unwrap()
        };
        let deleted = save();
        let live = save();
        api::delete_snapshot(&ctx, &deleted).unwrap();
        api::create_folder(&ctx, "ds3", "Bosses").unwrap();
        std::fs::write(fixture.backup_root.join("ds3/quick.json"), b"{").unwrap();

        let hub = Hub::start(Default::default(), Box::new(move || Ok(ctx.clone())));
        let done = run(
            Job::Snapshots {
                game: "ds3".into(),
                request: 0,
            },
            &hub,
        );
        hub.shutdown();
        let Done::Snapshots { result, .. } = done else {
            panic!("expected snapshot list");
        };
        let loaded = result.unwrap();
        assert!(loaded.quick.problem.is_some());
        assert_eq!(loaded.snapshots[0].id, live);
        assert_eq!(loaded.folders.folders[0].name, "Bosses");
        assert_eq!(loaded.trash[0].summary.id, deleted);
    }

    #[test]
    fn deleting_the_quick_slot_reports_the_fallback_and_undo_restores_it() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let older = api::quicksave(&ctx, &QuickRequest::new("ds3"))
            .unwrap()
            .backup
            .snapshot_id
            .unwrap();
        let newer = api::quicksave(&ctx, &QuickRequest::new("ds3"))
            .unwrap()
            .backup
            .snapshot_id
            .unwrap();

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
        let req = BackupRequest {
            game_slug: "ds3".into(),
            ..Default::default()
        };
        let a = api::backup_game(&ctx, &req).unwrap().snapshot_id.unwrap();
        let b = api::backup_game(&ctx, &req).unwrap().snapshot_id.unwrap();
        api::create_folder(&ctx, "ds3", "Bosses").unwrap();
        let Organized::Moved { ids, folder, .. } = organize(
            &ctx,
            "ds3",
            &Organize::MoveAll {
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
    fn move_many_restores_each_snapshots_previous_folder() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let req = BackupRequest {
            game_slug: "ds3".into(),
            ..Default::default()
        };
        let a = api::backup_game(&ctx, &req).unwrap().snapshot_id.unwrap();
        let b = api::backup_game(&ctx, &req).unwrap().snapshot_id.unwrap();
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
    fn set_attempts_job_writes_and_updates_snapshot_count() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let id = api::quicksave(&ctx, &QuickRequest::new("ds3"))
            .unwrap()
            .backup
            .snapshot_id
            .unwrap();
        api::quickload(&ctx, &QuickRequest::new("ds3")).unwrap();
        api::quickload(&ctx, &QuickRequest::new("ds3")).unwrap();

        let reset = Job::SetAttempts {
            id: id.clone(),
            attempts: 0,
        };
        assert!(reset.writes());

        let hub = Hub::start(Default::default(), Box::new(move || Ok(ctx.clone())));
        let Done::SetAttempts {
            id: done_id,
            result,
        } = run(reset, &hub)
        else {
            panic!("expected SetAttempts");
        };
        assert_eq!(done_id, id);
        assert_eq!(result.unwrap().attempts, 0);

        let Done::SetAttempts { result, .. } = run(
            Job::SetAttempts {
                id: id.clone(),
                attempts: 2,
            },
            &hub,
        ) else {
            panic!("expected SetAttempts");
        };
        assert_eq!(result.unwrap().attempts, 2);
        hub.shutdown();
    }
}
