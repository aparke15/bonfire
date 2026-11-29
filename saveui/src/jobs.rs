//! Core calls the window makes, each on a short-lived thread so the UI never
//! blocks. Every response carries what it was for, so the window can drop
//! answers to questions it no longer asks (another game selected, etc.).

use crate::Shared;
use savecore::{
    Context, SettingsOverrides, api,
    types::{
        BackupRequest, BackupResult, DetectGamesResult, EffectiveSettingsResult, QuickSelection,
        QuickSlotsResult, RestorePlanResult, RestoreRequest, RestoreResult, ShowSnapshotResult,
        SnapshotSummary,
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
        steam_id64: Option<String>,
    },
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

pub type Outcome<T> = Result<T, String>;

// Sent once per job over a channel; boxing the big results buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Done {
    Refresh(Outcome<(DetectGamesResult, EffectiveSettingsResult)>),
    Snapshots {
        game: String,
        result: Outcome<(Vec<SnapshotSummary>, QuickSlotsResult)>,
    },
    Details {
        id: String,
        result: Outcome<ShowSnapshotResult>,
    },
    Backup {
        game: String,
        result: Outcome<BackupResult>,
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
                Ok((snapshots, quick))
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
            steam_id64,
        } => Done::Backup {
            result: ctx.and_then(|ctx| {
                let request = BackupRequest {
                    game_slug: game.clone(),
                    steam_id64,
                    label: (!label.trim().is_empty()).then(|| label.trim().to_string()),
                    ..Default::default()
                };
                api::backup_game(&ctx, &request).map_err(text)
            }),
            game,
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

fn text(error: anyhow::Error) -> String {
    format!("{error:#}")
}
