//! The background half of the app: runs quicksave/quickload requested by
//! hotkeys, the tray or the window, owns the auto-backup services, and keeps
//! the activity log the window shows. It lives for the whole process, so all
//! of this keeps working while the window is closed.

use crate::{
    app_config::{self, AppSettings},
    elevation,
    focus::Gate,
    icons::{Icon, marker_for_game},
    notify,
    overlay::{self, Banner, Notice},
};
use camino::Utf8PathBuf;
use savecore::{
    Context, api,
    config::Settings,
    types::{QuickRequest, RestorePlanWarning, RunningProcess},
    watch::{AutoBackup, AutoBackupEvent, AutoBackupOptions, AutoTrigger},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const LOG_LIMIT: usize = 200;
/// The log file starts over (keeping one old copy) past this size.
const LOG_FILE_LIMIT: u64 = 1024 * 1024;

pub type RepaintHook = Box<dyn Fn() + Send>;
/// Builds the hub's [`Context`]: settings, manifests, Steam discovery. The
/// app passes `Context::load`; tests pass a fixture.
pub type ContextLoader = Box<dyn Fn() -> anyhow::Result<Context> + Send>;
/// Both hotkey backends can deliver the same key press.
const DUPLICATE_WINDOW: Duration = Duration::from_millis(400);
const AUTO_RETRY: Duration = Duration::from_secs(30);
/// How often the running games are checked, for the window's indicator.
const RUNNING_POLL: Duration = Duration::from_secs(2);
/// The same while no window shows the indicator. The check still runs, to warn
/// about games that hide key presses; quick actions make their own check.
const HIDDEN_RUNNING_POLL: Duration = Duration::from_secs(10);

/// What to do about [`HubState::keys_hidden`].
pub const KEYS_HIDDEN_HELP: &str = "Hotkeys can't reach Bonfire while the game has focus. \
     Start Bonfire as administrator too (it takes over from this one), \
     or start Steam and the game without administrator rights.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    Quicksave,
    Quickload,
    /// Instant quitout: the game quits to its title screen.
    Quitout,
}

impl QuickAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Quicksave => "Quicksave",
            Self::Quickload => "Quickload",
            Self::Quitout => "Quitout",
        }
    }

    /// The sound for how the action went.
    fn sound(self, worked: bool) -> notify::Sound {
        match (worked, self) {
            (false, _) => notify::Sound::Failure,
            (true, Self::Quicksave) => notify::Sound::Quicksave,
            (true, Self::Quickload) => notify::Sound::Quickload,
            (true, Self::Quitout) => notify::Sound::Quitout,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubCommand {
    /// From a hotkey or the tray: acts on the target game. `at` is when the
    /// key was pressed; see [`HubCommand::quick`].
    Quick {
        action: QuickAction,
        at: Instant,
        source: QuickSource,
    },
    /// From the window: acts on a specific game.
    QuickFor { action: QuickAction, game: String },
    /// Settings changed on disk: rebuild the [`Context`], re-read options
    /// and restart each auto-backup they change.
    ReloadSettings,
    /// Stop auto-backup (finishing any write in progress) and exit.
    Shutdown,
}

/// Where a [`HubCommand::Quick`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickSource {
    /// A hotkey: does nothing unless a supported game is running.
    Hotkey,
    /// The tray menu: with no game running, acts on the hotkey target.
    Tray,
}

impl HubCommand {
    /// A tray action happening now.
    pub fn quick(action: QuickAction) -> Self {
        Self::Quick {
            action,
            at: Instant::now(),
            source: QuickSource::Tray,
        }
    }

    /// A hotkey pressed now.
    pub fn hotkey(action: QuickAction) -> Self {
        Self::Quick {
            action,
            at: Instant::now(),
            source: QuickSource::Hotkey,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Error => "Error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time: String,
    pub level: LogLevel,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct ActivityLog {
    pub entries: Vec<LogEntry>,
    pub unread_warnings: usize,
    pub pending_error: Option<(u64, String)>,
    error_count: u64,
    first_error: bool,
}

impl ActivityLog {
    fn push(&mut self, entry: LogEntry) {
        match entry.level {
            LogLevel::Info => {}
            LogLevel::Warning => self.unread_warnings += 1,
            LogLevel::Error => {
                if self.error_count == 0 {
                    self.first_error = true;
                }
                self.error_count += 1;
                self.pending_error = Some((self.error_count, entry.text.clone()));
            }
        }
        self.entries.push(entry);
        let excess = self.entries.len().saturating_sub(LOG_LIMIT);
        self.entries.drain(..excess);
    }

    pub fn take_first_error(&mut self) -> bool {
        std::mem::take(&mut self.first_error)
    }

    pub fn dismiss_error(&mut self, id: u64) {
        // An error logged while the panel was drawing still needs attention.
        if self
            .pending_error
            .as_ref()
            .is_some_and(|(seen, _)| *seen == id)
        {
            self.pending_error = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoStatus {
    Watching,
    Failed(String),
}

/// The most recent successful quicksave or quickload, so the window can
/// flash the checkpoint card and refresh its attempt count even when
/// triggered from hotkeys or the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickEvent {
    pub seq: u64,
    pub game: String,
    pub at: Instant,
    /// For quickload, the restored snapshot ID and its confirmed attempt count.
    pub quickload_attempts: Option<(String, u32)>,
}

#[derive(Debug, Default)]
pub struct HubState {
    pub log: ActivityLog,
    pub auto: BTreeMap<String, AutoStatus>,
    /// Bumped whenever snapshots may have changed, so the window refreshes.
    pub snapshots_changed: u64,
    /// Last successful quicksave or quickload from any source (window,
    /// hotkey, or tray).
    pub last_quick: Option<QuickEvent>,
    pub busy: bool,
    pub stopped: bool,
    /// Slugs of the supported games running now (checked every
    /// [`RUNNING_POLL`], or [`HIDDEN_RUNNING_POLL`] without a window).
    pub running: BTreeSet<String>,
    /// Those of `running` that Windows hides key presses from the app for
    /// (see [`crate::elevation`]), so hotkeys don't work in them.
    pub keys_hidden: BTreeSet<String>,
}

/// Cloneable handle: send commands, read state, register a repaint hook.
///
/// The hub keeps the app's one [`Context`]. It is built at start and rebuilt
/// on [`HubCommand::ReloadSettings`] and on the window's refresh (so newly
/// installed games appear); everything else uses clones of it.
#[derive(Clone)]
pub struct Hub {
    commands: Sender<HubCommand>,
    pub state: Arc<Mutex<HubState>>,
    pub settings: Arc<Mutex<AppSettings>>,
    repaint: Arc<Mutex<Option<RepaintHook>>>,
    log_file: Arc<Mutex<Option<std::fs::File>>>,
    loader: Arc<Mutex<ContextLoader>>,
    /// The current context, or why it couldn't be built.
    context: Arc<Mutex<Result<Context, String>>>,
    /// Whether the window is closed to the tray (see [`Hub::set_window_shown`]).
    window_hidden: Arc<AtomicBool>,
    config_path: Arc<Option<Utf8PathBuf>>,
    /// The running games' processes, for the hotkeys (see [`crate::focus`]).
    pub gate: Arc<Gate>,
}

impl Hub {
    /// The caller builds the first context (the app needs one at startup to
    /// find its settings), so it isn't built twice. `loader` rebuilds it
    /// from then on.
    pub fn start(
        settings: AppSettings,
        config_path: Option<Utf8PathBuf>,
        context: anyhow::Result<Context>,
        loader: ContextLoader,
    ) -> Self {
        let (hub, inbox) = Self::with_context(settings, config_path, context, loader);
        let worker = hub.clone();
        thread::Builder::new()
            .name("hub".into())
            .spawn(move || Worker::new(worker).run(inbox))
            .expect("failed to start the hub thread");
        hub
    }

    /// A hub with its context built and no worker thread.
    #[cfg(test)]
    pub(crate) fn new(
        settings: AppSettings,
        loader: ContextLoader,
    ) -> (Self, Receiver<HubCommand>) {
        let context = loader();
        let loaded = context.as_ref().ok();
        let config_path = loaded.and_then(|ctx| ctx.settings().config_path.clone());
        Self::with_context(settings, config_path, context, loader)
    }

    fn with_context(
        settings: AppSettings,
        config_path: Option<Utf8PathBuf>,
        context: anyhow::Result<Context>,
        loader: ContextLoader,
    ) -> (Self, Receiver<HubCommand>) {
        let (commands, inbox) = mpsc::channel();
        let context = context.map_err(|error| format!("{error:#}"));
        let hub = Self {
            commands,
            state: Arc::default(),
            settings: Arc::new(Mutex::new(settings)),
            repaint: Arc::default(),
            log_file: Arc::default(),
            loader: Arc::new(Mutex::new(loader)),
            context: Arc::new(Mutex::new(context)),
            window_hidden: Arc::default(),
            config_path: Arc::new(config_path),
            gate: Arc::default(),
        };
        (hub, inbox)
    }

    /// Tells the hub whether there is a window to keep up to date. Running
    /// games are checked less often without one, and again soon after it is
    /// shown.
    pub fn set_window_shown(&self, shown: bool) {
        self.window_hidden.store(!shown, Ordering::Relaxed);
    }

    /// The settings file the app edits, which may not exist yet. It is known
    /// even when what the file says keeps the context from being built.
    pub fn config_path(&self) -> Option<Utf8PathBuf> {
        (*self.config_path).clone()
    }

    /// A clone of the current context.
    pub fn context(&self) -> Result<Context, String> {
        self.context.lock().unwrap().clone()
    }

    /// Discovered Steam roots from the current context (empty if loading failed).
    pub fn steam_roots(&self) -> Vec<Utf8PathBuf> {
        self.context
            .lock()
            .unwrap()
            .as_ref()
            .map(|ctx| ctx.steam().roots.clone())
            .unwrap_or_default()
    }

    /// The Steam account `[steam_ids]` picks for `game` in the current
    /// context (`None` if none is picked or loading failed). Unlike
    /// [`Self::context`] it copies only the one ID, so the window can ask
    /// every frame.
    pub fn configured_steam_id64(&self, game: &str) -> Option<String> {
        let context = self.context.lock().unwrap();
        context
            .as_ref()
            .ok()?
            .configured_steam_id64(game)
            .map(str::to_owned)
    }

    /// Whether `game` ran at the last running-game poll.
    pub fn is_running(&self, game: &str) -> bool {
        self.state.lock().unwrap().running.contains(game)
    }

    /// The slug and blocked state of the target from the last running-game
    /// poll. None while no game runs: the hotkeys are off then.
    pub fn hotkey_target_slug(&self, active: Option<&str>) -> Option<(String, bool)> {
        let state = self.state.lock().unwrap();
        if state.running.is_empty() {
            return None;
        }
        let slug = choose_target(&state.running, active).ok()?;
        let blocked = state.keys_hidden.contains(&slug);
        Some((slug, blocked))
    }

    /// The displayed name and blocked state of the target from the last running-game poll.
    pub fn hotkey_target(&self, active: Option<&str>) -> Option<(String, bool)> {
        let (slug, blocked) = self.hotkey_target_slug(active)?;
        let context = self.context.lock().unwrap();
        let game = context.as_ref().ok()?.game(&slug).ok()?;
        Some((game.manifest.name.clone(), blocked))
    }

    /// Rebuilds the context (rereading settings and manifests and
    /// rediscovering Steam) and returns it.
    pub fn reload_context(&self) -> Result<Context, String> {
        let loader = self.loader.lock().unwrap();
        let context = loader().map_err(|error| format!("{error:#}"));
        *self.context.lock().unwrap() = context.clone();
        context
    }

    /// Rebuilds the context for the window. When the last one couldn't be
    /// built and this one can, the hub also starts what it couldn't then.
    pub fn refresh_context(&self) -> Result<Context, String> {
        let was_broken = self.context.lock().unwrap().is_err();
        let context = self.reload_context();
        if was_broken && context.is_ok() {
            self.send(HubCommand::ReloadSettings);
        }
        context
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

    /// Also appends the activity log to `path` from now on. When the file
    /// has grown past [`LOG_FILE_LIMIT`] it moves to `<path>.old` first.
    pub fn set_log_file(&self, path: &camino::Utf8Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if std::fs::metadata(path).is_ok_and(|meta| meta.len() > LOG_FILE_LIMIT) {
            let _ = std::fs::rename(path, format!("{path}.old"));
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        *self.log_file.lock().unwrap() = Some(file);
        Ok(())
    }

    pub fn log(&self, level: LogLevel, text: impl Into<String>) {
        let now = chrono::Local::now();
        let text = text.into();
        if let Some(file) = self.log_file.lock().unwrap().as_mut() {
            use std::io::Write;
            let level_name = level.label().to_lowercase();
            let _ = writeln!(
                file,
                "{} {level_name:<7} {text}",
                now.format("%Y-%m-%d %H:%M:%S")
            );
        }
        let mut state = self.state.lock().unwrap();
        state.log.push(LogEntry {
            time: now.format("%H:%M:%S").to_string(),
            level,
            text,
        });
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
    /// What it runs with; see [`auto_settings`].
    settings: Settings,
}

/// The settings `game`'s auto-backup depends on: all of the core's, but the
/// Steam accounts of other games.
fn auto_settings(ctx: &Context, game: &str) -> Settings {
    let mut settings = ctx.settings().clone();
    settings.steam_ids.retain(|slug, _| slug == game);
    settings
}

#[derive(Debug)]
struct QuickOutcome {
    game: String,
    message: String,
    /// What the overlay says: a headline, and what to do next if anything.
    headline: String,
    advice: Option<&'static str>,
    quickload_attempts: Option<(String, u32)>,
}

struct Worker {
    hub: Hub,
    autos: BTreeMap<String, RunningAuto>,
    failed_autos: BTreeMap<String, Instant>,
    last_quick: Option<(QuickAction, Instant)>,
    last_running_check: Option<Instant>,
    /// Whether Windows hides a process's key presses from the app.
    hides_keys: fn(u32) -> bool,
}

impl Worker {
    fn new(hub: Hub) -> Self {
        Self {
            hub,
            autos: BTreeMap::new(),
            failed_autos: BTreeMap::new(),
            last_running_check: None,
            last_quick: None,
            hides_keys: elevation::hides_keys,
        }
    }

    fn run(mut self, inbox: Receiver<HubCommand>) {
        // The context was built when the hub started.
        self.apply_settings(self.hub.context());
        loop {
            match inbox.recv_timeout(Duration::from_millis(250)) {
                Ok(HubCommand::Shutdown) => break,
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.drain_auto_events();
            self.retry_failed_autos();
            self.check_running();
        }
        for (_, auto) in std::mem::take(&mut self.autos) {
            auto.service.stop();
        }
        self.hub.update(|state| state.stopped = true);
    }

    fn handle(&mut self, command: HubCommand) {
        match command {
            HubCommand::Quick { action, at, source } => {
                // Compares when the keys were pressed, not when the commands
                // are handled: a duplicate waits here while the first one is
                // carried out, often for longer than the window.
                if self.last_quick.is_some_and(|(last, previous)| {
                    last == action && at.saturating_duration_since(previous) < DUPLICATE_WINDOW
                }) {
                    return;
                }
                self.last_quick = Some((action, at));
                // The keys are let go at the next poll after the last game
                // exits. Until then they still arrive here, and must not
                // fall back to the hotkey target as the tray does.
                // The processes are read once, for this and for the target.
                let running = self.running_games();
                let none_running = !running.as_ref().is_ok_and(|games| !games.is_empty());
                if source == QuickSource::Hotkey && none_running {
                    self.last_running_check = None;
                    return;
                }
                let active = self.settings().active_game;
                let target = running.and_then(|games| choose_target(&games, active.as_deref()));
                self.quick(action, target);
            }
            HubCommand::QuickFor { action, game } => self.quick(action, Ok(game)),
            HubCommand::ReloadSettings => self.reload(),
            HubCommand::Shutdown => {}
        }
    }

    fn settings(&self) -> AppSettings {
        self.hub.settings.lock().unwrap().clone()
    }

    /// `game` is the game to act on, or why none could be chosen.
    fn quick(&mut self, action: QuickAction, game: anyhow::Result<String>) {
        self.hub.update(|state| state.busy = true);
        let outcome = self.run_quick(action, game);
        self.hub.update(|state| {
            state.busy = false;
            state.snapshots_changed += 1;
            // A quitout changes no snapshot for the window to show.
            if let Ok(result) = &outcome
                && action != QuickAction::Quitout
            {
                let seq = state.last_quick.as_ref().map_or(0, |event| event.seq) + 1;
                state.last_quick = Some(QuickEvent {
                    seq,
                    game: result.game.clone(),
                    at: Instant::now(),
                    quickload_attempts: result.quickload_attempts.clone(),
                });
            }
        });
        let settings = self.settings();
        let notifications = settings.notifications;
        if settings.sounds {
            notify::sound(action.sound(outcome.is_ok()));
        }
        if settings.overlay {
            overlay::show(notice(action, &outcome, &settings));
        }
        match outcome {
            Ok(result) => {
                self.hub.log(LogLevel::Info, &result.message);
                if notifications {
                    notify::show(action.label(), &result.message);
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

    fn run_quick(
        &self,
        action: QuickAction,
        game: anyhow::Result<String>,
    ) -> anyhow::Result<QuickOutcome> {
        let ctx = self.hub.context().map_err(anyhow::Error::msg)?;
        let settings = self.settings();
        let game = game?;
        let name = ctx.game(&game)?.manifest.name.clone();
        // The core applies the configured Steam account.
        let request = QuickRequest::new(game.clone());
        match action {
            QuickAction::Quicksave => {
                let result = api::quicksave(&ctx, &request)?;
                Ok(QuickOutcome {
                    game,
                    message: format!("{name}: quicksaved ({})", result.backup.display_id()),
                    headline: "Quicksaved".into(),
                    advice: None,
                    quickload_attempts: None,
                })
            }
            QuickAction::Quickload => {
                let request = QuickRequest {
                    quit_out_first: settings.quickload_quits_out,
                    ..request
                };
                let result = api::quickload(&ctx, &request)?;
                let running = result
                    .restore
                    .plan
                    .warnings
                    .contains(&RestorePlanWarning::RestoringWhileRunning);
                let mut message = if result.quit_out {
                    format!("{name}: quit out and loaded {}", result.snapshot_id)
                } else {
                    format!("{name}: loaded {}", result.snapshot_id)
                };
                if running {
                    message.push_str(". Load your character from the title screen now");
                }
                if result.maybe_loading {
                    message.push_str(
                        ". If the game was on a loading screen, quit out and quickload again",
                    );
                }
                // The snapshot's label, or else where it was made.
                let snapshot = &result.restore.plan.snapshot;
                let named = [&snapshot.label, &snapshot.location]
                    .into_iter()
                    .flatten()
                    .map(|name| name.trim())
                    .find(|name| !name.is_empty());
                Ok(QuickOutcome {
                    game,
                    message,
                    headline: match named {
                        Some(name) => format!("Loaded \"{name}\""),
                        None => "Quickloaded".into(),
                    },
                    advice: result
                        .maybe_loading
                        .then_some("On a loading screen? Quit out and quickload again"),
                    quickload_attempts: Some((result.snapshot_id, result.attempts)),
                })
            }
            QuickAction::Quitout => {
                // Pressed with nothing to quit: say so with the failure sound.
                if !api::quitout(&ctx, &game)?.quit_out {
                    anyhow::bail!(
                        "{name} has no character loaded (title screen or loading); nothing to quit"
                    );
                }
                Ok(QuickOutcome {
                    game,
                    message: format!("{name}: quit out to the title screen"),
                    headline: "Quit out".into(),
                    advice: None,
                    quickload_attempts: None,
                })
            }
        }
    }

    /// The supported games running right now, from a fresh look at the
    /// processes.
    fn running_games(&self) -> anyhow::Result<BTreeSet<String>> {
        let ctx = self.hub.context().map_err(anyhow::Error::msg)?;
        let activity = api::check_game_activity(&ctx, None)?;
        let running = activity.games.into_iter();
        Ok(running
            .filter(|game| !game.running_processes.is_empty())
            .map(|game| game.game_slug)
            .collect())
    }

    /// As the tray does it: on the running game, else the active one.
    #[cfg(test)]
    fn quick_on_target(&self, action: QuickAction) -> anyhow::Result<QuickOutcome> {
        let active = self.settings().active_game;
        let target = self.running_games();
        self.run_quick(
            action,
            target.and_then(|games| choose_target(&games, active.as_deref())),
        )
    }

    fn check_running(&mut self) {
        let poll = if self.hub.window_hidden.load(Ordering::Relaxed) {
            HIDDEN_RUNNING_POLL
        } else {
            RUNNING_POLL
        };
        if self
            .last_running_check
            .is_some_and(|at| at.elapsed() < poll)
        {
            return;
        }
        self.last_running_check = Some(Instant::now());
        let Ok(ctx) = self.hub.context() else {
            // Nothing the hotkeys do would work.
            self.hub.gate.set_games(BTreeSet::new());
            return;
        };
        let Ok(activity) = api::check_game_activity(&ctx, None) else {
            return;
        };
        let mut running = BTreeSet::new();
        let mut pids = BTreeSet::new();
        let mut keys_hidden = BTreeSet::new();
        let mut newly_hidden = Vec::new();
        let before = self.hub.state.lock().unwrap().keys_hidden.clone();
        for game in activity.games {
            if game.running_processes.is_empty() {
                continue;
            }
            let hidden = |process: &RunningProcess| (self.hides_keys)(process.pid);
            if game.running_processes.iter().any(hidden) {
                if !before.contains(&game.game_slug) {
                    newly_hidden.push(game.game_name);
                }
                keys_hidden.insert(game.game_slug.clone());
            }
            pids.extend(game.running_processes.iter().map(|process| process.pid));
            running.insert(game.game_slug);
        }
        self.hub.gate.set_games(pids);
        let state = self.hub.state.lock().unwrap();
        let changed = state.running != running || state.keys_hidden != keys_hidden;
        drop(state);
        if changed {
            self.hub.update(|state| {
                state.running = running;
                state.keys_hidden = keys_hidden;
            });
        }
        for game in newly_hidden {
            self.warn_keys_hidden(&game);
        }
    }

    fn warn_keys_hidden(&self, game: &str) {
        let settings = self.settings();
        if !settings.hotkeys_enabled {
            return;
        }
        let message = format!("{game} runs as administrator. {KEYS_HIDDEN_HELP}");
        self.hub.log(LogLevel::Warning, &message);
        if settings.notifications {
            notify::show("Hotkeys won't work in the game", &message);
        }
    }

    fn reload(&mut self) {
        let ctx = self.hub.reload_context();
        self.apply_settings(ctx);
    }

    /// Rereads the app settings and starts and stops auto-backup to match.
    fn apply_settings(&mut self, ctx: Result<Context, String>) {
        self.last_running_check = None;
        let (read, error) = app_config::load_app_settings(self.hub.config_path.as_deref());
        match error {
            None => *self.hub.settings.lock().unwrap() = read,
            // The app goes on with the settings it has. If there is no
            // context either, that is the same error, logged below.
            Some(error) if ctx.is_ok() => {
                self.hub.log(LogLevel::Error, format!("settings: {error}"));
            }
            Some(_) => {}
        }
        let settings = self.settings();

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
                self.hub.log(LogLevel::Error, error);
                return;
            }
        };
        for game in wanted {
            let running = self.autos.get(&game).map(|auto| &auto.settings);
            if running == Some(&auto_settings(&ctx, &game)) {
                continue;
            }
            // A running service keeps the context it was started with.
            self.drain_auto_events();
            if let Some(auto) = self.autos.remove(&game) {
                auto.service.stop();
            }
            self.start_auto(&ctx, &game);
        }
    }

    fn start_auto(&mut self, ctx: &Context, game: &str) {
        match AutoBackup::start(ctx.clone(), game, AutoBackupOptions::default()) {
            Ok((service, events)) => {
                self.failed_autos.remove(game);
                let auto = RunningAuto {
                    service,
                    events,
                    settings: auto_settings(ctx, game),
                };
                self.autos.insert(game.to_string(), auto);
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
        let Ok(ctx) = self.hub.context() else {
            return;
        };
        for game in due {
            self.start_auto(&ctx, &game);
        }
    }

    fn drain_auto_events(&self) {
        for (game, auto) in &self.autos {
            while let Ok(event) = auto.events.try_recv() {
                match event {
                    AutoBackupEvent::Watching { save_dir, .. } => {
                        self.hub.update(|state| {
                            state.auto.insert(game.clone(), AutoStatus::Watching);
                        });
                        self.hub.log(
                            LogLevel::Info,
                            format!("{game}: auto-backup watching {save_dir}"),
                        );
                    }
                    AutoBackupEvent::Backup { trigger, result } => {
                        if let Some(snapshot) = &result.snapshot {
                            let id = snapshot.display_id();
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
                    AutoBackupEvent::Error { message } => {
                        self.hub
                            .log(LogLevel::Warning, format!("{game}: auto-backup: {message}"));
                    }
                    AutoBackupEvent::SaveChanged
                    | AutoBackupEvent::GameStarted
                    | AutoBackupEvent::GameExited
                    | AutoBackupEvent::Stopped => {}
                }
            }
        }
    }
}

/// What the overlay shows for a quick action that ended in `outcome`.
fn notice(
    action: QuickAction,
    outcome: &anyhow::Result<QuickOutcome>,
    settings: &AppSettings,
) -> Notice {
    let colors = overlay::colors(settings);
    match outcome {
        Ok(result) => Notice {
            // A quickload with something to read keeps its text.
            banner: match (action, result.advice) {
                (QuickAction::Quicksave, _) => Some(Banner::Saved),
                (QuickAction::Quickload, None) => Some(Banner::Loaded),
                _ => None,
            },
            icon: marker_for_game(&result.game),
            failed: false,
            headline: result.headline.clone(),
            detail: result.advice.map(str::to_string),
            colors,
        },
        Err(error) => Notice {
            banner: None,
            icon: Icon::Warning,
            failed: true,
            headline: format!("{} failed", action.label()),
            detail: Some(format!("{error:#}")),
            colors,
        },
    }
}

/// The game a hotkey or the tray acts on: the one supported game that is
/// running, else the active game from settings.
fn choose_target(running: &BTreeSet<String>, active: Option<&str>) -> anyhow::Result<String> {
    if running.len() == 1 {
        return Ok(running.first().unwrap().clone());
    }
    if let Some(active) = active.filter(|active| running.is_empty() || running.contains(*active)) {
        return Ok(active.to_string());
    }
    if running.is_empty() {
        anyhow::bail!("no supported game is running and no active game is selected");
    }
    anyhow::bail!(
        "several games are running ({}); select the active game in the app",
        running
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_keeps_errors_pending_and_only_the_first_opens_the_drawer() {
        let (hub, _inbox) = Hub::new(
            AppSettings::default(),
            Box::new(|| anyhow::bail!("not needed")),
        );
        hub.log(LogLevel::Error, "first error");
        for _ in 0..LOG_LIMIT {
            hub.log(LogLevel::Info, "quicksaved");
        }
        let first = {
            let mut state = hub.state.lock().unwrap();
            assert!(state.log.take_first_error());
            assert_eq!(state.log.entries.len(), LOG_LIMIT);
            let (id, text) = state.log.pending_error.as_ref().unwrap();
            assert_eq!(text, "first error");
            *id
        };

        hub.log(LogLevel::Warning, "warning");
        hub.log(LogLevel::Error, "second error");
        let mut state = hub.state.lock().unwrap();
        assert_eq!(state.log.unread_warnings, 1);
        assert!(!state.log.take_first_error());
        state.log.dismiss_error(first);
        let (second, text) = state.log.pending_error.as_ref().unwrap();
        assert_eq!(text, "second error");
        let second = *second;
        state.log.dismiss_error(second);
        assert!(state.log.pending_error.is_none());
    }

    #[test]
    fn log_file_gets_every_entry_and_rolls_over_when_large() {
        let dir = savecore::test_support::temp_dir();
        let path = dir.join("logs/saveui.log");
        let (hub, _inbox) = Hub::new(
            AppSettings::default(),
            Box::new(|| anyhow::bail!("not needed")),
        );
        hub.set_log_file(&path).unwrap();
        hub.log(LogLevel::Info, "quicksaved");
        hub.log(LogLevel::Error, "Quickload failed: no quicksave");
        let text = std::fs::read_to_string(&path).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("info    quicksaved"), "{text}");
        assert!(
            lines[1].ends_with("error   Quickload failed: no quicksave"),
            "{text}"
        );

        std::fs::write(&path, vec![b'x'; LOG_FILE_LIMIT as usize + 1]).unwrap();
        hub.set_log_file(&path).unwrap();
        hub.log(LogLevel::Info, "fresh");
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("fresh\n"));
        assert!(std::fs::metadata(format!("{path}.old")).unwrap().len() > LOG_FILE_LIMIT);
    }

    fn games(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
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

    mod with_fixture {
        use super::*;
        use savecore::{
            quitout::{
                QuitoutPolicy,
                fake::{FakeGame, FakeMemory},
            },
            stable::StableReadPolicy,
            test_support::{Fixture, SharedProcesses},
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        const DS3_EXE: &str = "DarkSoulsIII.exe";

        struct Setup {
            fixture: Arc<Fixture>,
            processes: SharedProcesses,
            /// How many times the hub built its context.
            loads: Arc<AtomicUsize>,
            hub: Hub,
        }

        /// A hub (without its thread) whose contexts come from a DS3 fixture
        /// and see `processes` as the process table.
        fn setup() -> Setup {
            let fixture = Arc::new(Fixture::ds3());
            let processes = SharedProcesses::default();
            let loads = Arc::new(AtomicUsize::new(0));
            let loader: ContextLoader = {
                let (fixture, processes, loads) =
                    (fixture.clone(), processes.clone(), loads.clone());
                Box::new(move || {
                    loads.fetch_add(1, Ordering::SeqCst);
                    Ok(fixture.ctx_with(processes.clone()))
                })
            };
            let (hub, _inbox) = Hub::new(AppSettings::default(), loader);
            Setup {
                fixture,
                processes,
                loads,
                hub,
            }
        }

        fn quicksaves(setup: &Setup) -> usize {
            api::quick_slots(&setup.fixture.ctx(), "ds3")
                .unwrap()
                .quicksaves
                .len()
        }

        #[test]
        fn pill_has_no_target_when_none_are_running() {
            let Setup { hub, .. } = setup();
            assert_eq!(hub.hotkey_target(None), None);
            assert_eq!(hub.hotkey_target(Some("ds3")), None);
        }

        #[test]
        fn pill_uses_the_only_running_game_and_its_blocked_state() {
            let Setup { hub, .. } = setup();
            hub.update(|state| {
                state.running.insert("elden-ring".into());
                state.keys_hidden.insert("elden-ring".into());
            });
            assert_eq!(
                hub.hotkey_target(Some("ds3")),
                Some(("Elden Ring".into(), true))
            );
            hub.update(|state| state.keys_hidden.clear());
            assert_eq!(
                hub.hotkey_target(Some("ds3")),
                Some(("Elden Ring".into(), false))
            );
        }

        #[test]
        fn pill_requires_a_running_active_game_when_several_are_running() {
            let Setup { hub, .. } = setup();
            hub.update(|state| {
                state.running = games(&["ds3", "elden-ring"]);
                state.keys_hidden.insert("elden-ring".into());
            });
            assert_eq!(
                hub.hotkey_target(Some("ds3")),
                Some(("Dark Souls III".into(), false))
            );
            assert_eq!(hub.hotkey_target(Some("sekiro")), None);
            assert_eq!(hub.hotkey_target(None), None);
        }

        #[test]
        fn run_quick_quicksaves_the_running_game() {
            let setup = setup();
            setup.processes.set_running(DS3_EXE);
            setup.hub.settings.lock().unwrap().active_game = Some("elden-ring".into());

            let outcome = Worker::new(setup.hub.clone())
                .quick_on_target(QuickAction::Quicksave)
                .unwrap();

            assert_eq!(outcome.game, "ds3");
            assert!(
                outcome.message.contains("quicksaved (ds3/"),
                "{}",
                outcome.message
            );
            assert_eq!(quicksaves(&setup), 1);
            // The quick action used the hub's context, not a new one.
            assert_eq!(setup.loads.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn a_hotkey_does_nothing_with_no_game_running_and_the_tray_still_acts() {
            let setup = setup();
            {
                let mut settings = setup.hub.settings.lock().unwrap();
                settings.active_game = Some("ds3".into());
                settings.notifications = false;
                settings.sounds = false;
            }
            let mut worker = Worker::new(setup.hub.clone());
            let later = |presses: u32| Instant::now() + DUPLICATE_WINDOW * 2 * presses;

            // The poll hasn't noticed yet that the game exited, so the key
            // is still the app's.
            worker.last_running_check = Some(Instant::now());
            worker.handle(HubCommand::hotkey(QuickAction::Quicksave));
            assert_eq!(quicksaves(&setup), 0);
            assert!(setup.hub.state.lock().unwrap().log.entries.is_empty());
            assert!(worker.last_running_check.is_none(), "poll again at once");

            worker.handle(HubCommand::Quick {
                action: QuickAction::Quicksave,
                at: later(1),
                source: QuickSource::Tray,
            });
            assert_eq!(quicksaves(&setup), 1);

            setup.processes.set_running(DS3_EXE);
            worker.handle(HubCommand::Quick {
                action: QuickAction::Quicksave,
                at: later(2),
                source: QuickSource::Hotkey,
            });
            assert_eq!(quicksaves(&setup), 2);
        }

        #[test]
        fn the_poll_tells_the_hotkeys_which_processes_are_games() {
            let setup = setup();
            let mut worker = Worker::new(setup.hub.clone());
            let check = |worker: &mut Worker| {
                worker.last_running_check = None;
                worker.check_running();
                setup.hub.gate.games().len()
            };

            assert_eq!(check(&mut worker), 0);
            setup.processes.set_running(DS3_EXE);
            assert_eq!(check(&mut worker), 1);
            setup.processes.set(Vec::new());
            assert_eq!(check(&mut worker), 0);
        }

        #[test]
        fn run_quick_falls_back_to_the_active_game() {
            let setup = setup();
            let worker = Worker::new(setup.hub.clone());
            let error = worker.quick_on_target(QuickAction::Quicksave).unwrap_err();
            assert!(error.to_string().contains("no active game"), "{error}");

            setup.hub.settings.lock().unwrap().active_game = Some("ds3".into());
            let outcome = worker.quick_on_target(QuickAction::Quicksave).unwrap();
            assert_eq!(outcome.game, "ds3");
            assert!(
                outcome.message.contains("quicksaved (ds3/"),
                "{}",
                outcome.message
            );
            assert_eq!(quicksaves(&setup), 1);
        }

        /// A hub whose DS3 fixture runs the fake game for instant quitout.
        fn quitout_setup(game: FakeGame) -> (Arc<Fixture>, FakeMemory, Hub) {
            let fixture = Arc::new(Fixture::ds3());
            let memory = FakeMemory::new(game);
            let loader: ContextLoader = {
                let (fixture, memory) = (fixture.clone(), memory.clone());
                Box::new(move || {
                    Ok(fixture
                        .ctx_with(SharedProcesses::running(DS3_EXE))
                        .with_memory_provider(memory.clone())
                        .with_quitout_policy(QuitoutPolicy {
                            poll: Duration::from_millis(5),
                            quiet: Duration::from_millis(10),
                            save_grace: Duration::from_millis(20),
                            ..QuitoutPolicy::default()
                        }))
                })
            };
            let (hub, _inbox) = Hub::new(AppSettings::default(), loader);
            (fixture, memory, hub)
        }

        #[test]
        fn quitout_reports_what_it_did() {
            let (_fixture, memory, hub) = quitout_setup(FakeGame::ds3(true));
            let outcome = Worker::new(hub)
                .quick_on_target(QuickAction::Quitout)
                .unwrap();
            assert_eq!(
                outcome.message,
                "Dark Souls III: quit out to the title screen"
            );
            assert_eq!(memory.game().writes.len(), 1);

            // At the title screen there's nothing to quit: an error, for the
            // error sound.
            let (_fixture, memory, hub) = quitout_setup(FakeGame::ds3(false));
            let error = Worker::new(hub)
                .quick_on_target(QuickAction::Quitout)
                .unwrap_err();
            assert!(error.to_string().contains("no character loaded"), "{error}");
            assert!(memory.game().writes.is_empty());
        }

        #[test]
        fn the_overlay_says_what_happened() {
            let mut game = FakeGame::ds3(true);
            game.unload_on_write = Some(FakeGame::ds3_player());
            let (fixture, _memory, hub) = quitout_setup(game);
            let settings = AppSettings {
                theme: "ember".into(),
                ..AppSettings::default()
            };
            let worker = Worker::new(hub.clone());
            let shown = |action| notice(action, &worker.quick_on_target(action), &settings);

            // Nothing to load yet: the failure and its reason.
            let failed = shown(QuickAction::Quickload);
            assert!(failed.failed);
            assert_eq!(failed.icon, Icon::Warning);
            assert_eq!(failed.headline, "Quickload failed");
            assert_eq!(failed.banner, None);
            assert!(failed.detail.is_some_and(|reason| !reason.is_empty()));

            let saved = shown(QuickAction::Quicksave);
            assert_eq!(saved.headline, "Quicksaved");
            assert_eq!(saved.banner, Some(Banner::Saved));
            assert_eq!(saved.icon, Icon::Bonfire);
            assert_eq!(saved.detail, None);
            assert!(!saved.failed);
            assert_eq!(saved.colors, overlay::colors(&settings));

            // The quick slot by its label, once it has one.
            let loaded = worker.quick_on_target(QuickAction::Quickload).unwrap();
            assert_eq!(loaded.headline, "Quickloaded");
            let (snapshot, _) = loaded.quickload_attempts.unwrap();
            api::label_snapshot(&fixture.ctx(), &snapshot, Some("Vordt")).unwrap();
            let loaded = shown(QuickAction::Quickload);
            assert_eq!(loaded.headline, "Loaded \"Vordt\"");
            assert_eq!(loaded.banner, Some(Banner::Loaded));

            let quit = shown(QuickAction::Quitout);
            assert_eq!(quit.headline, "Quit out");
            assert_eq!(quit.banner, None);

            // No character is loaded now, as on a loading screen.
            hub.settings.lock().unwrap().quickload_quits_out = true;
            let loaded = shown(QuickAction::Quickload);
            assert_eq!(loaded.headline, "Loaded \"Vordt\"");
            assert_eq!(loaded.banner, None);
            assert!(
                loaded
                    .detail
                    .is_some_and(|advice| advice.contains("loading screen"))
            );
            assert!(!loaded.failed);
        }

        #[test]
        fn quickload_quits_out_first_when_set() {
            let mut game = FakeGame::ds3(true);
            game.unload_on_write = Some(FakeGame::ds3_player());
            let (fixture, memory, hub) = quitout_setup(game);
            api::quicksave(&fixture.ctx(), &QuickRequest::new("ds3")).unwrap();
            let worker = Worker::new(hub.clone());

            // Off by default.
            let outcome = worker.quick_on_target(QuickAction::Quickload).unwrap();
            assert!(
                outcome.message.starts_with("Dark Souls III: loaded"),
                "{}",
                outcome.message
            );
            assert!(memory.game().writes.is_empty());

            hub.settings.lock().unwrap().quickload_quits_out = true;
            let outcome = worker.quick_on_target(QuickAction::Quickload).unwrap();
            assert!(
                outcome
                    .message
                    .starts_with("Dark Souls III: quit out and loaded"),
                "{}",
                outcome.message
            );
            assert!(!outcome.message.contains("loading screen"));
            assert_eq!(memory.game().writes.len(), 1);

            // Now no character is loaded, as on a loading screen.
            let outcome = worker.quick_on_target(QuickAction::Quickload).unwrap();
            assert!(
                outcome.message.ends_with(
                    "now. If the game was on a loading screen, quit out and quickload again"
                ),
                "{}",
                outcome.message
            );
        }

        /// One press reaches the hub through two listeners. The second copy
        /// waits in the inbox while the first is carried out, which for a
        /// large save takes longer than the duplicate window.
        #[test]
        fn one_press_counts_once_even_when_the_action_is_slow() {
            let fixture = Arc::new(Fixture::ds3());
            fixture.write_config("[app]\nnotifications = false\nsounds = false\n");
            let loader: ContextLoader = {
                let fixture = fixture.clone();
                Box::new(move || {
                    let slow = StableReadPolicy {
                        retry_delay: DUPLICATE_WINDOW + Duration::from_millis(200),
                        timeout: Duration::from_secs(10),
                    };
                    Ok(fixture
                        .ctx_with(SharedProcesses::running(DS3_EXE))
                        .with_stable_read(slow))
                })
            };
            let (hub, inbox) = Hub::new(AppSettings::default(), loader);
            hub.send(HubCommand::hotkey(QuickAction::Quicksave));
            hub.send(HubCommand::hotkey(QuickAction::Quicksave));
            // A real second press, later.
            hub.send(HubCommand::Quick {
                action: QuickAction::Quicksave,
                at: Instant::now() + DUPLICATE_WINDOW * 2,
                source: QuickSource::Hotkey,
            });
            hub.send(HubCommand::Shutdown);
            Worker::new(hub).run(inbox);

            let saves = api::quick_slots(&fixture.ctx(), "ds3").unwrap().quicksaves;
            assert_eq!(saves.len(), 2);
        }

        #[test]
        fn the_poll_tracks_running_games() {
            let setup = setup();
            let mut worker = Worker::new(setup.hub.clone());
            let running = || setup.hub.state.lock().unwrap().running.clone();

            worker.check_running();
            assert!(running().is_empty());

            setup.processes.set_running(DS3_EXE);
            worker.last_running_check = None;
            worker.check_running();
            assert_eq!(running().into_iter().collect::<Vec<_>>(), ["ds3"]);

            setup.processes.set(Vec::new());
            // Not due again yet.
            worker.check_running();
            assert_eq!(running().len(), 1);
            worker.last_running_check = None;
            worker.check_running();
            assert!(running().is_empty());
        }

        #[test]
        fn the_poll_slows_down_without_a_window() {
            let setup = setup();
            let mut worker = Worker::new(setup.hub.clone());
            let running = || setup.hub.state.lock().unwrap().running.len();
            let checked = Instant::now().checked_sub(RUNNING_POLL * 2).unwrap();
            setup.processes.set_running(DS3_EXE);

            setup.hub.set_window_shown(false);
            worker.last_running_check = Some(checked);
            worker.check_running();
            assert_eq!(running(), 0);

            // Showing the window makes the overdue check due at once.
            setup.hub.set_window_shown(true);
            worker.check_running();
            assert_eq!(running(), 1);
        }

        #[test]
        fn a_game_whose_keys_are_hidden_is_warned_about_once() {
            let setup = setup();
            setup.hub.settings.lock().unwrap().notifications = false;
            let mut worker = Worker::new(setup.hub.clone());
            worker.hides_keys = |_| true;
            let mut check = |exe: Option<&str>| {
                match exe {
                    Some(exe) => setup.processes.set_running(exe),
                    None => setup.processes.set(Vec::new()),
                }
                worker.last_running_check = None;
                worker.check_running();
                let state = setup.hub.state.lock().unwrap();
                (state.keys_hidden.len(), state.log.entries.len())
            };

            assert_eq!(check(None), (0, 0));
            assert_eq!(check(Some(DS3_EXE)), (1, 1));
            assert_eq!(check(Some(DS3_EXE)), (1, 1));
            assert_eq!(check(None), (0, 1));
            // Started again: warned again.
            assert_eq!(check(Some(DS3_EXE)), (1, 2));

            let log = &setup.hub.state.lock().unwrap().log.entries;
            assert_eq!(log[0].level, LogLevel::Warning);
            assert!(
                log[0].text.contains("runs as administrator"),
                "{}",
                log[0].text
            );
        }

        #[test]
        fn reload_settings_rebuilds_the_context() {
            let setup = setup();
            let mut worker = Worker::new(setup.hub.clone());
            assert_eq!(setup.loads.load(Ordering::SeqCst), 1);
            let before = setup.hub.context().unwrap().settings().backup_root.clone();

            setup
                .fixture
                .write_config("[paths]\nbackup_root = \"elsewhere\"\n");
            worker.handle(HubCommand::ReloadSettings);

            assert_eq!(setup.loads.load(Ordering::SeqCst), 2);
            let after = setup.hub.context().unwrap().settings().backup_root.clone();
            assert_ne!(after, before);
            assert!(after.ends_with("elsewhere"), "{after}");
        }

        #[test]
        fn the_configured_steam_account_follows_the_reloaded_context() {
            let setup = setup();
            let mut worker = Worker::new(setup.hub.clone());
            assert_eq!(setup.hub.configured_steam_id64("ds3"), None);

            let account = "76561198000000042";
            setup
                .fixture
                .write_config(&format!("[steam_ids]\nds3 = \"{account}\"\n"));
            // Until the hub reloads, it answers from the context it has.
            assert_eq!(setup.hub.configured_steam_id64("ds3"), None);
            worker.handle(HubCommand::ReloadSettings);

            assert_eq!(
                setup.hub.configured_steam_id64("ds3").as_deref(),
                Some(account)
            );
            assert_eq!(setup.hub.configured_steam_id64("elden-ring"), None);
        }

        #[test]
        fn changed_settings_reach_a_running_auto_backup() {
            const ON: &str = "[app]\nauto_backup = [\"ds3\"]\n";
            let setup = setup();
            let fixture = &setup.fixture;
            let other = "76561198000000042";
            let other_dir = fixture.add_steam_account(other, b"other account");
            let mut worker = Worker::new(setup.hub.clone());
            // Saves `config`, then waits for the backup a started service
            // takes of the save it watches.
            let mut reload = |config: &str, save: &camino::Utf8Path| {
                let contents = format!("{}{config}", save.parent().unwrap());
                std::fs::write(save, contents).unwrap();
                let changes = || setup.hub.state.lock().unwrap().snapshots_changed;
                let before = changes();
                fixture.write_config(&format!("{config}{ON}"));
                worker.handle(HubCommand::ReloadSettings);
                let deadline = Instant::now() + Duration::from_secs(10);
                while changes() == before {
                    assert!(Instant::now() < deadline, "no auto-backup with {config}");
                    thread::sleep(Duration::from_millis(10));
                    worker.drain_auto_events();
                }
                let snapshots = api::game_snapshots(&setup.hub.context().unwrap(), "ds3");
                snapshots.unwrap().snapshots
            };

            let account = format!(
                "[steam_ids]\nds3 = \"{}\"\n",
                savecore::test_support::STEAM_ID
            );
            let save = fixture.save_file();
            reload(&format!("{account}[retention]\nauto = 1\n"), &save);
            let kept = reload(&format!("{account}[retention]\nauto = 9\n"), &save);
            assert_eq!(kept.len(), 2, "pruned with the old retention");

            let folder = format!("[paths]\nbackup_root = '{}'\n", fixture.dir.join("new"));
            assert_eq!(reload(&format!("{folder}{account}"), &save).len(), 1);

            let account = format!("[steam_ids]\nds3 = \"{other}\"\n");
            let kept = reload(
                &format!("{folder}{account}"),
                &other_dir.join("DS30001.sl2"),
            );
            assert_eq!(kept[0].steam_id64.as_deref(), Some(other));
        }

        #[test]
        fn a_broken_config_keeps_the_settings_and_auto_backup() {
            const APP: &str = "[app]\nhotkeys_enabled = false\nauto_backup = [\"ds3\"]\n";
            let fixture = Arc::new(Fixture::ds3());
            let loader: ContextLoader = {
                let fixture = fixture.clone();
                Box::new(move || {
                    Context::load_with(Default::default(), &fixture.environment())?;
                    Ok(fixture.ctx())
                })
            };
            fixture.write_config(APP);
            let (hub, inbox) = Hub::new(AppSettings::default(), loader);
            let mut worker = Worker::new(hub.clone());
            worker.handle(HubCommand::ReloadSettings);
            assert!(worker.autos.contains_key("ds3"));

            let bad_value = format!("{APP}sounds = false\n[retention]\nquick = \"ten\"\n");
            for config in [bad_value.as_str(), "[app\n"] {
                fixture.write_config(config);
                worker.handle(HubCommand::ReloadSettings);
                assert!(hub.context().is_err());
                let settings = worker.settings();
                assert!(!settings.hotkeys_enabled, "{config}");
                assert!(!settings.sounds, "{config}");
                assert!(worker.autos.contains_key("ds3"), "{config}");
            }

            // As after starting the app with that file.
            worker.autos.clear();
            fixture.write_config(APP);
            assert!(inbox.try_recv().is_err());
            hub.refresh_context().unwrap();
            worker.handle(inbox.try_recv().unwrap());
            assert!(worker.autos.contains_key("ds3"));
            hub.refresh_context().unwrap();
            assert!(inbox.try_recv().is_err(), "nothing to recover from");
        }

        #[test]
        fn auto_backup_keeps_running_through_unrelated_changes() {
            let settings = |config: &str| {
                let fixture = Fixture::ds3();
                fixture.write_config(config);
                let mut settings = auto_settings(&fixture.ctx(), "ds3");
                // These differ from fixture to fixture.
                (settings.config_path, settings.manifests_path) = (None, None);
                settings.backup_root = Default::default();
                settings
            };
            let before = settings("[steam_ids]\nds3 = \"76561198000000042\"\n");
            let unrelated = "[steam_ids]\nds3 = \"76561198000000042\"\n\
                 elden-ring = \"76561198000000043\"\n[app]\nsounds = false\n";
            assert_eq!(settings(unrelated), before);
        }

        #[test]
        fn quick_records_last_quick_only_on_success() {
            let setup = setup();
            {
                let mut settings = setup.hub.settings.lock().unwrap();
                settings.notifications = false;
                settings.sounds = false;
            }
            let mut worker = Worker::new(setup.hub.clone());

            // Fails when no game is running and no active game is chosen.
            worker.handle(HubCommand::quick(QuickAction::Quicksave));
            assert!(setup.hub.state.lock().unwrap().last_quick.is_none());

            // Succeeds via hotkey/tray route when the game runs.
            setup.processes.set_running(DS3_EXE);
            worker.handle(HubCommand::Quick {
                action: QuickAction::Quicksave,
                at: Instant::now() + DUPLICATE_WINDOW * 2,
                source: QuickSource::Hotkey,
            });
            let first = setup
                .hub
                .state
                .lock()
                .unwrap()
                .last_quick
                .clone()
                .expect("quicksave recorded");
            assert_eq!(first.seq, 1);
            assert_eq!(first.game, "ds3");
            assert_eq!(first.quickload_attempts, None);

            // Succeeds via window route for quickload.
            worker.handle(HubCommand::QuickFor {
                action: QuickAction::Quickload,
                game: "ds3".into(),
            });
            let second = setup
                .hub
                .state
                .lock()
                .unwrap()
                .last_quick
                .clone()
                .expect("quickload recorded");
            assert_eq!(second.seq, 2);
            assert_eq!(second.game, "ds3");
            assert_eq!(second.quickload_attempts.as_ref().map(|(_, n)| *n), Some(1));

            // A second quickload increments the confirmed count to 2.
            worker.handle(HubCommand::QuickFor {
                action: QuickAction::Quickload,
                game: "ds3".into(),
            });
            let third = setup
                .hub
                .state
                .lock()
                .unwrap()
                .last_quick
                .clone()
                .expect("second quickload recorded");
            assert_eq!(third.seq, 3);
            assert_eq!(third.quickload_attempts.as_ref().map(|(_, n)| *n), Some(2));
        }
    }
}
