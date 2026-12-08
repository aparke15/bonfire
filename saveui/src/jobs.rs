//! Core calls the window makes, each on a short-lived thread so the UI never
//! blocks. Every response carries what it was for, so the window can drop
//! answers to questions it no longer asks (another game selected, etc.).

use crate::Shared;
use savecore::{
    Context, SettingsOverrides, api,
    types::{
        BackupRequest, BackupResult, CharactersRequest, CharactersResult, CopyCharacterRequest,
        CopyCharacterResult, DetectGamesResult, EffectiveSettingsResult, ListFoldersResult,
        QuickSelection, QuickSlotsResult, RestorePlanResult, RestoreRequest, RestoreResult,
        ShowSnapshotResult, SnapshotSummary, TrashEntry,
    },
};
use std::sync::mpsc::{self, Receiver, Sender};

/// Exactly what a restore preview was computed for. The restore button only
/// runs a restore with the same key, so what you confirm is what you saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanKey {
    pub game: String,
    pub snapshot: String,
    pub steam_id64: Option<String>,
    pub allow_while_running: bool,
}

impl PlanKey {
    fn request(&self) -> RestoreRequest {
        RestoreRequest {
            game_slug: self.game.clone(),
            snapshot: self.snapshot.clone(),
            steam_id64: self.steam_id64.clone(),
            allow_while_running: self.allow_while_running,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Job {
    Refresh,
    Snapshots {
        game: String,
    },
    Details {
        id: String,
    },
    Backup {
        game: String,
        label: String,
        folder: Option<String>,
        steam_id64: Option<String>,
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
        steam_id64: Option<String>,
    },
    CopyCharacter(CopyCharacterRequest),
    Plan(PlanKey),
    Restore(PlanKey),
    Label {
        id: String,
        label: String,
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
    Delete {
        id: String,
    },
    RestoreFromTrash {
        id: String,
    },
    /// Permanently deletes these trashed snapshots, or (`None`) the game's
    /// whole trash.
    DeleteForever {
        ids: Option<Vec<String>>,
    },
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
        result: Outcome<GameSnapshots>,
    },
    Details {
        id: String,
        result: Outcome<ShowSnapshotResult>,
    },
    Backup {
        game: String,
        result: Outcome<BackupResult>,
    },
    /// A message for the status line.
    Organize {
        game: String,
        result: Outcome<String>,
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
    SelectQuick {
        game: String,
        result: Outcome<QuickSlotsResult>,
    },
}

pub struct Jobs {
    sender: Sender<Done>,
    receiver: Receiver<Done>,
    in_flight: usize,
    shared: Shared,
}

impl Jobs {
    pub fn new(shared: Shared) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            in_flight: 0,
            shared,
        }
    }

    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }

    pub fn spawn(&mut self, job: Job) {
        self.in_flight += 1;
        let sender = self.sender.clone();
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let _ = sender.send(run(job));
            shared.wake();
        });
    }

    pub fn finished(&mut self) -> Vec<Done> {
        let done = self.receiver.try_iter().collect::<Vec<_>>();
        self.in_flight -= done.len().min(self.in_flight);
        done
    }
}

fn run(job: Job) -> Done {
    let ctx = Context::load(SettingsOverrides::default()).map_err(text);
    match job {
        Job::Refresh => Done::Refresh(ctx.and_then(|ctx| {
            let games = api::detect_games(&ctx).map_err(text)?;
            Ok((games, api::effective_settings(&ctx)))
        })),
        Job::Snapshots { game } => Done::Snapshots {
            result: ctx.and_then(|ctx| {
                let snapshots = api::list_snapshots(&ctx, Some(&game))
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
        },
        Job::Details { id } => Done::Details {
            result: ctx.and_then(|ctx| api::show_snapshot(&ctx, &id).map_err(text)),
            id,
        },
        Job::Backup {
            game,
            label,
            folder,
            steam_id64,
        } => Done::Backup {
            result: ctx.and_then(|ctx| {
                let request = BackupRequest {
                    game_slug: game.clone(),
                    steam_id64,
                    label: (!label.trim().is_empty()).then(|| label.trim().to_string()),
                    folder,
                    ..Default::default()
                };
                api::backup_game(&ctx, &request).map_err(text)
            }),
            game,
        },
        Job::Organize { game, action } => Done::Organize {
            result: ctx.and_then(|ctx| organize(&ctx, &game, action).map_err(text)),
            game,
        },
        Job::Characters {
            live,
            game,
            snapshot,
            file,
            steam_id64,
        } => Done::Characters {
            result: ctx.and_then(|ctx| {
                api::list_characters(
                    &ctx,
                    &CharactersRequest {
                        game_slug: game.clone(),
                        snapshot: snapshot.clone(),
                        file,
                        steam_id64,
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
        Job::Plan(key) => Done::Plan {
            result: ctx.and_then(|ctx| api::plan_restore(&ctx, &key.request()).map_err(text)),
            key,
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
        Job::SelectQuick { game, selection } => Done::SelectQuick {
            result: ctx.and_then(|ctx| api::select_quick(&ctx, &game, &selection).map_err(text)),
            game,
        },
    }
}

fn organize(ctx: &Context, game: &str, action: Organize) -> anyhow::Result<String> {
    Ok(match action {
        Organize::CreateFolder { name } => {
            format!(
                "Folder \"{}\" is ready",
                api::create_folder(ctx, game, &name)?
            )
        }
        Organize::RenameFolder { from, to } => {
            let name = api::rename_folder(ctx, game, &from, &to)?;
            format!("Renamed folder \"{from}\" to \"{name}\"")
        }
        Organize::RemoveFolder { name } => {
            let unfiled = api::remove_folder(ctx, game, &name)?;
            format!("Removed folder \"{name}\"; {unfiled} snapshot(s) are now unfiled")
        }
        Organize::Move { id, folder } => {
            let summary = api::move_snapshot(ctx, &id, folder.as_deref())?;
            match summary.folder {
                Some(folder) => format!("Moved {id} to \"{folder}\""),
                None => format!("{id} is no longer in a folder"),
            }
        }
        Organize::Delete { id } => {
            api::delete_snapshot(ctx, &id)?;
            format!("Moved {id} to the trash")
        }
        Organize::RestoreFromTrash { id } => {
            api::restore_from_trash(ctx, &id)?;
            format!("Restored {id} from the trash")
        }
        Organize::DeleteForever { ids } => {
            let deleted = api::empty_trash(ctx, Some(game), ids.as_deref())?;
            format!("Deleted {} snapshot(s) for good", deleted.len())
        }
    })
}

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}
