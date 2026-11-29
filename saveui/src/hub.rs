//! The background half of the app: runs quicksave/quickload requested by
//! hotkeys, the tray or the window, owns the auto-backup services, and keeps
//! the activity log the window shows. It lives for the whole process, so all
//! of this keeps working while the window is closed.

use crate::{
    app_config::{self, AppSettings},
    notify,
};
use savecore::{
    Context, SettingsOverrides, api,
    types::{QuickRequest, RestorePlanWarning},
    watch::{AutoBackup, AutoBackupEvent, AutoBackupOptions, AutoTrigger},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const LOG_LIMIT: usize = 200;

pub type RepaintHook = Box<dyn Fn() + Send>;
/// Both hotkey backends can deliver the same key press.
const DUPLICATE_WINDOW: Duration = Duration::from_millis(400);
const AUTO_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    Quicksave,
    Quickload,
}

impl QuickAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Quicksave => "Quicksave",
            Self::Quickload => "Quickload",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubCommand {
    /// From a hotkey or the tray: acts on the target game.
    Quick(QuickAction),
    /// From the window: acts on a specific game.
    QuickFor { action: QuickAction, game: String },
    /// Settings changed on disk: restart auto-backup and re-read options.
    ReloadSettings,
    /// Stop auto-backup (finishing any write in progress) and exit.
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time: String,
    pub level: LogLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoStatus {
    Watching { save_dir: String },
    Failed(String),
}

#[derive(Debug, Default)]
pub struct HubState {
    pub log: Vec<LogEntry>,
    pub auto: BTreeMap<String, AutoStatus>,
    /// Bumped whenever snapshots may have changed, so the window refreshes.
    pub snapshots_changed: u64,
    pub busy: bool,
    pub stopped: bool,
}

/// Cloneable handle: send commands, read state, register a repaint hook.
#[derive(Clone)]
pub struct Hub {
    commands: Sender<HubCommand>,
    pub state: Arc<Mutex<HubState>>,
    pub settings: Arc<Mutex<AppSettings>>,
    repaint: Arc<Mutex<Option<RepaintHook>>>,
}

impl Hub {
    pub fn start(settings: AppSettings) -> Self {
        let (commands, inbox) = mpsc::channel();
        let hub = Self {
            commands,
            state: Arc::default(),
            settings: Arc::new(Mutex::new(settings)),
            repaint: Arc::default(),
        };
        let worker = hub.clone();
        thread::Builder::new()
            .name("hub".into())
            .spawn(move || Worker::new(worker).run(inbox))
            .expect("failed to start the hub thread");
        hub.send(HubCommand::ReloadSettings);
        hub
    }

    pub fn send(&self, command: HubCommand) {
        let _ = self.commands.send(command);
    }

    /// Stops auto-backup cleanly; waits up to a few seconds.
    pub fn shutdown(&self) {
        self.send(HubCommand::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.state.lock().unwrap().stopped && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn sender(&self) -> Sender<HubCommand> {
        self.commands.clone()
    }

    /// Called after every state change (the window requests a repaint).
    pub fn set_repaint(&self, repaint: Option<RepaintHook>) {
        *self.repaint.lock().unwrap() = repaint;
    }

    pub fn log(&self, level: LogLevel, text: impl Into<String>) {
        let mut state = self.state.lock().unwrap();
        state.log.push(LogEntry {
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            level,
            text: text.into(),
        });
        let excess = state.log.len().saturating_sub(LOG_LIMIT);
        state.log.drain(..excess);
        drop(state);
        self.repaint();
    }

    fn repaint(&self) {
        if let Some(repaint) = self.repaint.lock().unwrap().as_ref() {
            repaint();
        }
    }

    fn update(&self, change: impl FnOnce(&mut HubState)) {
        change(&mut self.state.lock().unwrap());
        self.repaint();
    }
}

struct RunningAuto {
    service: AutoBackup,
    events: Receiver<AutoBackupEvent>,
}

struct Worker {
    hub: Hub,
    autos: BTreeMap<String, RunningAuto>,
    failed_autos: BTreeMap<String, Instant>,
    last_quick: Option<(QuickAction, Instant)>,
}

impl Worker {
    fn new(hub: Hub) -> Self {
        Self {
            hub,
            autos: BTreeMap::new(),
            failed_autos: BTreeMap::new(),
            last_quick: None,
        }
    }

    fn run(mut self, inbox: Receiver<HubCommand>) {
        loop {
            match inbox.recv_timeout(Duration::from_millis(250)) {
                Ok(HubCommand::Shutdown) => break,
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.drain_auto_events();
            self.retry_failed_autos();
        }
        for (_, auto) in std::mem::take(&mut self.autos) {
            auto.service.stop();
        }
        self.hub.update(|state| state.stopped = true);
    }

    fn handle(&mut self, command: HubCommand) {
        match command {
            HubCommand::Quick(action) => {
                let now = Instant::now();
                if self
                    .last_quick
                    .is_some_and(|(last, at)| last == action && now - at < DUPLICATE_WINDOW)
                {
                    return;
                }
                self.last_quick = Some((action, now));
                self.quick(action, None);
            }
            HubCommand::QuickFor { action, game } => self.quick(action, Some(game)),
            HubCommand::ReloadSettings => self.reload(),
            HubCommand::Shutdown => {}
        }
    }

    fn settings(&self) -> AppSettings {
        self.hub.settings.lock().unwrap().clone()
    }

    fn quick(&mut self, action: QuickAction, game: Option<String>) {
        self.hub.update(|state| state.busy = true);
        let outcome = self.run_quick(action, game);
        self.hub.update(|state| {
            state.busy = false;
            state.snapshots_changed += 1;
        });
        let notifications = self.settings().notifications;
        match outcome {
            Ok(message) => {
                self.hub.log(LogLevel::Info, &message);
                if notifications {
                    notify::show(action.label(), &message);
                }
            }
            Err(error) => {
                let message = format!("{} failed: {error:#}", action.label());
                self.hub.log(LogLevel::Error, &message);
                if notifications {
                    notify::show(&format!("{} failed", action.label()), &format!("{error:#}"));
                }
            }
        }
    }

    fn run_quick(&self, action: QuickAction, game: Option<String>) -> anyhow::Result<String> {
        let ctx = Context::load(SettingsOverrides::default())?;
        let settings = self.settings();
        let game = match game {
            Some(game) => game,
            None => target_game(&ctx, &settings)?,
        };
        let name = ctx.game(&game)?.manifest.name.clone();
        let request = QuickRequest {
            game_slug: game.clone(),
            steam_id64: settings.steam_ids.get(&game).cloned(),
        };
        match action {
            QuickAction::Quicksave => {
                let result = api::quicksave(&ctx, &request)?;
                let id = result
                    .backup
                    .snapshot_id
                    .unwrap_or(result.backup.snapshot_dir);
                Ok(format!("{name}: quicksaved ({id})"))
            }
            QuickAction::Quickload => {
                let result = api::quickload(&ctx, &request)?;
                let running = result
                    .restore
                    .plan
                    .warnings
                    .contains(&RestorePlanWarning::RestoringWhileRunning);
                let mut message = format!("{name}: loaded {}", result.snapshot_id);
                if running {
                    message.push_str(". Load your character from the title screen now");
                }
                Ok(message)
            }
        }
    }

    fn reload(&mut self) {
        let ctx = Context::load(SettingsOverrides::default());
        let path = ctx
            .as_ref()
            .ok()
            .and_then(|ctx| app_config::config_path(ctx.settings()).ok());
        let (settings, error) = app_config::load_app_settings(path.as_deref());
        if let Some(error) = error {
            self.hub.log(LogLevel::Error, format!("settings: {error}"));
        }
        *self.hub.settings.lock().unwrap() = settings.clone();

        let wanted = settings.auto_backup.clone();
        let stale = self
            .autos
            .keys()
            .filter(|game| !wanted.contains(game))
            .cloned()
            .collect::<Vec<_>>();
        for game in stale {
            if let Some(auto) = self.autos.remove(&game) {
                auto.service.stop();
                self.hub
                    .log(LogLevel::Info, format!("{game}: auto-backup stopped"));
            }
        }
        self.failed_autos.retain(|game, _| wanted.contains(game));
        self.hub
            .update(|state| state.auto.retain(|game, _| wanted.contains(game)));
        let ctx = match ctx {
            Ok(ctx) => ctx,
            Err(error) => {
                self.hub.log(LogLevel::Error, format!("{error:#}"));
                return;
            }
        };
        for game in wanted {
            if !self.autos.contains_key(&game) {
                self.start_auto(&ctx, &game, &settings);
            }
        }
    }

    fn start_auto(&mut self, ctx: &Context, game: &str, settings: &AppSettings) {
        let options = AutoBackupOptions {
            steam_id64: settings.steam_ids.get(game).cloned(),
            ..Default::default()
        };
        match AutoBackup::start(ctx.clone(), game, options) {
            Ok((service, events)) => {
                self.failed_autos.remove(game);
                self.autos
                    .insert(game.to_string(), RunningAuto { service, events });
            }
            Err(error) => {
                let message = format!("{error:#}");
                // Log only the first failure; retries are silent.
                if !self.failed_autos.contains_key(game) {
                    self.hub.log(
                        LogLevel::Warning,
                        format!("{game}: auto-backup not running: {message}"),
                    );
                }
                self.failed_autos.insert(game.to_string(), Instant::now());
                self.hub.update(|state| {
                    state
                        .auto
                        .insert(game.to_string(), AutoStatus::Failed(message));
                });
            }
        }
    }

    fn retry_failed_autos(&mut self) {
        let due = self
            .failed_autos
            .iter()
            .filter(|(_, at)| at.elapsed() >= AUTO_RETRY)
            .map(|(game, _)| game.clone())
            .collect::<Vec<_>>();
        if due.is_empty() {
            return;
        }
        let Ok(ctx) = Context::load(SettingsOverrides::default()) else {
            return;
        };
        let settings = self.settings();
        for game in due {
            self.start_auto(&ctx, &game, &settings);
        }
    }

    fn drain_auto_events(&mut self) {
        let mut stopped = Vec::new();
        for (game, auto) in &self.autos {
            while let Ok(event) = auto.events.try_recv() {
                match event {
                    AutoBackupEvent::Watching { save_dir, .. } => {
                        self.hub.update(|state| {
                            state.auto.insert(
                                game.clone(),
                                AutoStatus::Watching {
                                    save_dir: save_dir.to_string(),
                                },
                            );
                        });
                        self.hub.log(
                            LogLevel::Info,
                            format!("{game}: auto-backup watching {save_dir}"),
                        );
                    }
                    AutoBackupEvent::Backup { trigger, result } => {
                        if let Some(snapshot) = &result.snapshot {
                            let id = snapshot
                                .snapshot_id
                                .as_deref()
                                .unwrap_or(&snapshot.snapshot_dir);
                            let why = match trigger {
                                AutoTrigger::Started => "on start",
                                AutoTrigger::SaveChanged => "save changed",
                                AutoTrigger::GameExited => "game exited",
                            };
                            self.hub
                                .log(LogLevel::Info, format!("{game}: auto-backup {id} ({why})"));
                            self.hub.update(|state| state.snapshots_changed += 1);
                        }
                    }
                    AutoBackupEvent::Error { message, .. } => {
                        self.hub
                            .log(LogLevel::Warning, format!("{game}: auto-backup: {message}"));
                    }
                    AutoBackupEvent::Stopped => stopped.push(game.clone()),
                    AutoBackupEvent::SaveChanged
                    | AutoBackupEvent::GameStarted
                    | AutoBackupEvent::GameExited => {}
                }
            }
        }
        for game in stopped {
            self.autos.remove(&game);
            self.failed_autos.insert(game, Instant::now());
        }
    }
}

/// The game hotkeys act on: the one supported game that is running, else
/// the active game from settings.
pub fn target_game(ctx: &Context, settings: &AppSettings) -> anyhow::Result<String> {
    let activity = api::check_game_activity(ctx, None)?;
    let running = activity
        .games
        .iter()
        .filter(|game| !game.running_processes.is_empty())
        .map(|game| game.game_slug.clone())
        .collect::<Vec<_>>();
    choose_target(&running, settings.active_game.as_deref())
}

fn choose_target(running: &[String], active: Option<&str>) -> anyhow::Result<String> {
    match running {
        [only] => Ok(only.clone()),
        [] => active.map(str::to_string).ok_or_else(|| {
            anyhow::anyhow!("no supported game is running and no active game is selected")
        }),
        several => match active {
            Some(active) if several.iter().any(|game| game == active) => Ok(active.to_string()),
            _ => anyhow::bail!(
                "several games are running ({}); select the active game in the app",
                several.join(", ")
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn games(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn running_game_wins_over_active_game() {
        assert_eq!(
            choose_target(&games(&["ds3"]), Some("elden-ring")).unwrap(),
            "ds3"
        );
    }

    #[test]
    fn active_game_is_used_when_nothing_runs() {
        assert_eq!(
            choose_target(&[], Some("elden-ring")).unwrap(),
            "elden-ring"
        );
        assert!(choose_target(&[], None).is_err());
    }

    #[test]
    fn several_running_games_need_the_active_one() {
        let running = games(&["ds3", "elden-ring"]);
        assert_eq!(
            choose_target(&running, Some("elden-ring")).unwrap(),
            "elden-ring"
        );
        assert!(
            choose_target(&running, Some("sekiro"))
                .unwrap_err()
                .to_string()
                .contains("several")
        );
    }
}
