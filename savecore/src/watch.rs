//! Auto-backup: a background service that takes `Auto` snapshots of one
//! game's saves.
//!
//! Two triggers:
//!
//! - **Save changed.** The save directory is watched (`notify`). Events for
//!   files matching the game's save patterns start a quiet period; once no
//!   further event has arrived for [`AutoBackupOptions::debounce`], a backup
//!   is attempted. A game writing its save in several steps therefore yields
//!   one snapshot.
//! - **Game exited.** The process table is polled every
//!   [`AutoBackupOptions::poll_interval`]; when the game goes from running to
//!   not running, a backup is attempted.
//!
//! Each attempt goes through [`api::auto_backup`]: it takes the backup-root
//! lock only for that write, reads the files once they are stable, and skips
//! the snapshot when the files already match an existing snapshot of the
//! game (so a restore, or a quicksave followed by the game's own write of
//! the same data, doesn't produce duplicates).
//!
//! Progress is reported as [`AutoBackupEvent`]s on a channel. The service
//! stops when [`AutoBackup::stop`] is called or the handle is dropped.

use crate::{
    api,
    context::Context,
    process, save_files,
    types::{AutoBackupRequest, AutoBackupResult},
};
use anyhow::Context as _;
use camino::Utf8PathBuf;
use notify::{EventKind, RecursiveMode, Watcher, event::AccessKind};
use serde::Serialize;
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct AutoBackupOptions {
    pub steam_id64: Option<String>,
    /// Quiet time after the last save-file change before backing up.
    pub debounce: Duration,
    /// How often to check whether the game is running.
    pub poll_interval: Duration,
}

impl Default for AutoBackupOptions {
    fn default() -> Self {
        Self {
            steam_id64: None,
            debounce: Duration::from_secs(3),
            poll_interval: Duration::from_secs(2),
        }
    }
}

/// Why a backup was attempted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoTrigger {
    Started,
    SaveChanged,
    GameExited,
}

/// Serialized as the CLI's `watch --json` output.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AutoBackupEvent {
    /// Watching has begun.
    Watching {
        save_dir: Utf8PathBuf,
        game_running: bool,
    },
    /// A save file changed; a backup follows after the quiet period.
    SaveChanged,
    GameStarted,
    GameExited,
    /// A backup attempt finished: a new snapshot, or `unchanged_since` set.
    Backup {
        trigger: AutoTrigger,
        result: Box<AutoBackupResult>,
    },
    /// Something failed; the service keeps running.
    Error {
        message: String,
    },
    /// The service has shut down; no further events follow.
    Stopped,
}

enum Message {
    Fs(notify::Result<notify::Event>),
    Stop,
}

/// A running auto-backup service. Dropping it stops the service.
pub struct AutoBackup {
    control: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl AutoBackup {
    /// Starts watching `game_slug`. Fails up front if the game or its save
    /// directory can't be resolved or watched.
    pub fn start(
        ctx: Context,
        game_slug: &str,
        options: AutoBackupOptions,
    ) -> anyhow::Result<(Self, Receiver<AutoBackupEvent>)> {
        let game = ctx.game(game_slug)?;
        let steam_id64 = ctx.steam_id64_for(game_slug, options.steam_id64.as_deref());
        let (source, _) = crate::take::resolve_source(&ctx, &game, steam_id64.as_deref())?;
        let save_dir = Utf8PathBuf::from(&source.path);
        let patterns = save_files::compile_patterns(&game.manifest.patterns);
        let manifest = game.manifest.clone();

        let (control, inbox) = mpsc::channel();
        let fs_events = control.clone();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = fs_events.send(Message::Fs(event));
        })
        .context("failed to start the file watcher")?;
        watcher
            .watch(save_dir.as_std_path(), RecursiveMode::Recursive)
            .with_context(|| format!("failed to watch {save_dir}"))?;
        let running = move |ctx: &Context| {
            process::activity_warnings(&manifest, ctx.processes())
                .map(|warnings| !warnings.is_empty())
        };
        let game_running = running(&ctx)?;

        let (events, receiver) = mpsc::channel();
        let request = AutoBackupRequest {
            game_slug: game_slug.to_string(),
            steam_id64,
        };
        let thread = thread::Builder::new()
            .name(format!("auto-backup-{game_slug}"))
            .spawn(move || {
                // Owned by the thread so it lives exactly as long as the loop.
                let _watcher = watcher;
                let send = |event| {
                    let _ = events.send(event);
                };
                send(AutoBackupEvent::Watching {
                    save_dir,
                    game_running,
                });
                let attempt = |trigger| match api::auto_backup(&ctx, &request) {
                    Ok(result) => send(AutoBackupEvent::Backup {
                        trigger,
                        result: Box::new(result),
                    }),
                    Err(error) => send(AutoBackupEvent::Error {
                        message: format!("{error:#}"),
                    }),
                };
                // Catches changes made while nothing was watching.
                attempt(AutoTrigger::Started);

                let mut was_running = game_running;
                let mut check_failed = false;
                let mut next_poll = Instant::now() + options.poll_interval;
                let mut last_change: Option<Instant> = None;
                loop {
                    let wake = last_change.map_or(next_poll, |changed| {
                        next_poll.min(changed + options.debounce)
                    });
                    match inbox.recv_timeout(wake.saturating_duration_since(Instant::now())) {
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Ok(Message::Fs(Ok(event))) => {
                            let relevant = is_relevant(&event.kind)
                                && event.paths.iter().any(|path| is_save_file(path, &patterns));
                            if relevant {
                                if last_change.is_none() {
                                    send(AutoBackupEvent::SaveChanged);
                                }
                                last_change = Some(Instant::now());
                            }
                        }
                        Ok(Message::Fs(Err(error))) => send(AutoBackupEvent::Error {
                            message: format!("file watcher: {error}"),
                        }),
                        Err(RecvTimeoutError::Timeout) => {}
                    }

                    let now = Instant::now();
                    if last_change.is_some_and(|changed| now >= changed + options.debounce) {
                        last_change = None;
                        attempt(AutoTrigger::SaveChanged);
                    }
                    if now >= next_poll {
                        next_poll = now + options.poll_interval;
                        let checked = running(&ctx);
                        let failed_before = std::mem::replace(&mut check_failed, checked.is_err());
                        match checked {
                            Ok(true) if !was_running => {
                                was_running = true;
                                send(AutoBackupEvent::GameStarted);
                            }
                            Ok(false) if was_running => {
                                was_running = false;
                                send(AutoBackupEvent::GameExited);
                                // The exit backup covers any pending change.
                                last_change = None;
                                attempt(AutoTrigger::GameExited);
                            }
                            Ok(_) => {}
                            // Once until it works again, not on every poll.
                            Err(_) if failed_before => {}
                            Err(error) => send(AutoBackupEvent::Error {
                                message: format!("process check: {error:#}"),
                            }),
                        }
                    }
                }
                send(AutoBackupEvent::Stopped);
            })
            .context("failed to start the auto-backup thread")?;

        Ok((
            Self {
                control,
                thread: Some(thread),
            },
            receiver,
        ))
    }

    /// Stops the service and waits for it to finish any backup in progress.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for AutoBackup {
    fn drop(&mut self) {
        let _ = self.control.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Writes, creations, removals and renames; not reads or metadata-only
/// access.
fn is_relevant(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(notify::event::AccessMode::Write)) => true,
        EventKind::Access(_) | EventKind::Other => false,
        _ => true,
    }
}

fn is_save_file(path: &Path, patterns: &[glob::Pattern]) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    save_files::matches_any(patterns, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        snapshot::SnapshotKind,
        test_support::{Fixture, SharedProcesses},
    };
    use std::{
        fs,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    const WAIT: Duration = Duration::from_secs(10);

    fn fast() -> AutoBackupOptions {
        AutoBackupOptions {
            debounce: Duration::from_millis(100),
            poll_interval: Duration::from_millis(20),
            ..Default::default()
        }
    }

    /// Waits for the first event `pick` accepts, skipping others.
    fn wait_for<T>(
        events: &Receiver<AutoBackupEvent>,
        mut pick: impl FnMut(&AutoBackupEvent) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("timed out waiting for an auto-backup event");
            if let AutoBackupEvent::Error { message } = &event {
                panic!("auto-backup error: {message}");
            }
            if let Some(value) = pick(&event) {
                return value;
            }
        }
    }

    fn backup_from(
        trigger: AutoTrigger,
    ) -> impl FnMut(&AutoBackupEvent) -> Option<AutoBackupResult> {
        move |event| match event {
            AutoBackupEvent::Backup { trigger: t, result } if *t == trigger => {
                Some((**result).clone())
            }
            _ => None,
        }
    }

    #[test]
    fn startup_backup_then_change_creates_one_auto_snapshot() {
        let fixture = Fixture::ds3();
        let (service, events) = AutoBackup::start(fixture.ctx(), "ds3", fast()).unwrap();

        let first = wait_for(&events, backup_from(AutoTrigger::Started));
        assert_eq!(
            first.snapshot.unwrap().metadata.unwrap().kind,
            SnapshotKind::Auto
        );

        // Several writes in quick succession settle into one snapshot. A
        // backup needs the backup-root lock before it reads, so holding the
        // lock keeps it from reading between two of these writes, however
        // long the machine stalls there.
        let ctx = fixture.ctx();
        let lock = ctx.lock_backup_root().unwrap();
        for step in 0..3 {
            fs::write(fixture.save_file(), format!("progress {step}")).unwrap();
        }
        drop(lock);
        let changed = wait_for(&events, backup_from(AutoTrigger::SaveChanged));
        let id = changed.snapshot.unwrap().snapshot_id.unwrap();
        let shown = api::show_snapshot(&fixture.ctx(), &id).unwrap();
        let saved = crate::archive::read_entries(
            &Utf8PathBuf::from(&shown.snapshot.dir).join(crate::snapshot::PAYLOAD_FILE),
            &["DS30000.sl2"],
        )
        .unwrap();
        assert_eq!(saved[0].1, b"progress 2");

        // Unrelated files are ignored.
        fs::write(fixture.save_dir.join("GraphicsConfig.xml"), b"gfx").unwrap();
        service.stop();
        let rest = events.iter().collect::<Vec<_>>();
        assert!(matches!(rest.last(), Some(AutoBackupEvent::Stopped)));
        assert_eq!(fixture.kinds(), [SnapshotKind::Auto; 2]);
    }

    #[test]
    fn unchanged_saves_are_not_backed_up_again() {
        let fixture = Fixture::ds3();
        let manual = fixture.backup("ds3");
        let (_service, events) = AutoBackup::start(fixture.ctx(), "ds3", fast()).unwrap();

        let result = wait_for(&events, backup_from(AutoTrigger::Started));
        assert!(result.snapshot.is_none());
        assert_eq!(result.unchanged_since, manual.snapshot_id);

        // Rewriting identical contents is a change event but not new data.
        fs::write(fixture.save_file(), b"fake save").unwrap();
        let result = wait_for(&events, backup_from(AutoTrigger::SaveChanged));
        assert!(result.snapshot.is_none());
        assert_eq!(fixture.kinds(), [SnapshotKind::Manual]);
    }

    #[test]
    fn game_exit_triggers_a_backup() {
        let fixture = Fixture::ds3();
        let processes = SharedProcesses::running("DarkSoulsIII.exe");
        let ctx = fixture.ctx().with_process_provider(processes.clone());
        let (_service, events) = AutoBackup::start(
            ctx,
            "ds3",
            AutoBackupOptions {
                // Too long for the change itself to be backed up.
                debounce: Duration::from_secs(3600),
                ..fast()
            },
        )
        .unwrap();
        let game_running = wait_for(&events, |event| match event {
            AutoBackupEvent::Watching { game_running, .. } => Some(*game_running),
            _ => None,
        });
        assert!(game_running);
        wait_for(&events, backup_from(AutoTrigger::Started));

        fs::write(fixture.save_file(), b"after the boss").unwrap();
        processes.set(Vec::new());
        wait_for(&events, |event| {
            matches!(event, AutoBackupEvent::GameExited).then_some(())
        });
        let result = wait_for(&events, backup_from(AutoTrigger::GameExited));
        assert!(result.snapshot.is_some());

        processes.set_running("DarkSoulsIII.exe");
        wait_for(&events, |event| {
            matches!(event, AutoBackupEvent::GameStarted).then_some(())
        });
    }

    #[test]
    fn a_failing_process_check_is_reported_once_until_it_works_again() {
        /// Fails while the flag is set.
        struct Flaky(Arc<AtomicBool>, SharedProcesses);
        impl crate::process::ProcessProvider for Flaky {
            fn running_processes(&self) -> anyhow::Result<Vec<crate::process::ProcessInfo>> {
                anyhow::ensure!(!self.0.load(Ordering::SeqCst), "no process list");
                self.1.running_processes()
            }
        }
        let fixture = Fixture::ds3();
        let failing = Arc::new(AtomicBool::new(false));
        let processes = SharedProcesses::running("DarkSoulsIII.exe");
        let ctx = fixture
            .ctx()
            .with_process_provider(Flaky(failing.clone(), processes.clone()));
        let (_service, events) = AutoBackup::start(ctx, "ds3", fast()).unwrap();
        wait_for(&events, backup_from(AutoTrigger::Started));

        for turn in 0..2 {
            failing.store(true, Ordering::SeqCst);
            // About ten polls.
            thread::sleep(Duration::from_millis(200));
            // The game stops or starts, to show the check works again.
            if turn == 0 {
                processes.set(Vec::new());
            } else {
                processes.set_running("DarkSoulsIII.exe");
            }
            failing.store(false, Ordering::SeqCst);
            let mut errors = 0;
            loop {
                match events.recv_timeout(WAIT).unwrap() {
                    AutoBackupEvent::Error { message } => {
                        assert!(message.contains("no process list"), "{message}");
                        errors += 1;
                    }
                    AutoBackupEvent::GameExited | AutoBackupEvent::GameStarted => break,
                    _ => {}
                }
            }
            assert_eq!(errors, 1);
            if turn == 0 {
                wait_for(&events, backup_from(AutoTrigger::GameExited));
            }
        }
    }

    #[test]
    fn auto_snapshots_are_pruned_to_the_retention_count() {
        let fixture = Fixture::ds3();
        fixture.write_config("[retention]\nauto = 2\n");
        let ctx = fixture.ctx();
        let request = AutoBackupRequest {
            game_slug: "ds3".into(),
            steam_id64: None,
        };
        let mut pruned = Vec::new();
        for step in 0..4 {
            fs::write(fixture.save_file(), format!("step {step}")).unwrap();
            pruned.extend(api::auto_backup(&ctx, &request).unwrap().pruned);
        }
        assert_eq!(pruned.len(), 2);
        assert_eq!(fixture.kinds(), [SnapshotKind::Auto; 2]);
    }

    #[test]
    fn watches_the_configured_account_unless_the_options_name_one() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second live save");
        fixture.write_config("[steam_ids]\nds3 = \"76561198000000001\"\n");
        let watched = |steam_id64: Option<&str>| {
            let options = AutoBackupOptions {
                steam_id64: steam_id64.map(str::to_string),
                ..fast()
            };
            let (service, events) = AutoBackup::start(fixture.ctx(), "ds3", options).unwrap();
            let save_dir = wait_for(&events, |event| match event {
                AutoBackupEvent::Watching { save_dir, .. } => Some(save_dir.clone()),
                _ => None,
            });
            service.stop();
            save_dir
        };

        assert_eq!(watched(None), other);
        assert_eq!(
            watched(Some(crate::test_support::STEAM_ID)),
            fixture.save_dir
        );
    }

    #[test]
    fn starting_fails_for_a_missing_save_directory() {
        let fixture = Fixture::ds3();
        fs::remove_dir_all(&fixture.save_dir).unwrap();
        let err = AutoBackup::start(fixture.ctx(), "ds3", fast())
            .err()
            .unwrap();
        assert!(err.to_string().contains("no save directory"), "{err}");
    }
}
