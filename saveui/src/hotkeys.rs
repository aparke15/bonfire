//! Global hotkeys for quicksave, quickload and (when bound) instant quitout.
//!
//! - `global-hotkey`: `RegisterHotKey` on Windows, an X11 key grab on Linux.
//!   On a Wayland desktop that grab goes through XWayland, which still fires
//!   while a Proton game (an XWayland window) has focus — confirmed on sway
//!   in Phase 0.
//! - On Linux, a key grab on the game's own X server as well, when that isn't
//!   the one above ([`crate::game_server`]), as in the Steam Deck's Game Mode.
//! - On Wayland, the desktop's GlobalShortcuts portal as well, where it
//!   exists (KDE, GNOME, Hyprland). Some desktops ask the user to confirm or
//!   bind the keys themselves; Hyprland ignores the suggested keys.
//!
//! - On Windows, a low-level keyboard hook as well ([`crate::keyhook`]), for
//!   games that switch `RegisterHotKey` hotkeys off while focused.
//!
//! All deliver to the hub, which drops the duplicate when several fire.
//!
//! The keys are held only while [`crate::focus`]'s rule says they are on, so
//! other programs get them the rest of the time. Taking them and letting go
//! happens on a thread of its own, the only one that touches
//! `GlobalHotKeyManager`: the main thread can't do it, because it sleeps
//! while the window is closed (Linux) or hidden. On Windows the thread runs
//! the message loop `RegisterHotKey` needs and hears from Windows when
//! another window comes to the front. The portal can't give a key back, so
//! its shortcuts only do nothing while the keys are off.

#[cfg(target_os = "linux")]
use crate::game_server::Listener;
use crate::{
    app_config::AppSettings,
    focus::Gate,
    hub::{HubCommand, QuickAction},
};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

/// The window's handle on the hotkeys. Everything it asks for is carried out
/// by the keys' thread before the call returns.
pub struct Hotkeys {
    /// The actions with a key in the settings; none while hotkeys are off or
    /// paused.
    bound: Arc<Mutex<Vec<QuickAction>>>,
    paused: bool,
    report: Arc<Mutex<Report>>,
    remote: Option<Remote>,
    #[cfg(target_os = "linux")]
    gate: Arc<Gate>,
    #[cfg(target_os = "linux")]
    portal: Option<portal::Portal>,
    #[cfg(target_os = "linux")]
    hub: Sender<HubCommand>,
}

/// How the last attempt to take the keys went. It outlives letting them go,
/// so a key that couldn't be taken in game still shows in the window.
#[derive(Default)]
struct Report {
    status: String,
    /// Whether the keys have been taken since they last changed.
    tried: bool,
    registered: Vec<QuickAction>,
    /// The keys on the games' own X servers, for the servers tried so far.
    #[cfg(target_os = "linux")]
    game_servers: crate::game_server::Problems,
}

enum Command {
    /// The keys to hold while the gate is on: none while hotkeys are off or
    /// paused. Answers when done.
    Keys(Vec<(QuickAction, String)>, Sender<()>),
    /// The gate may have changed.
    Sync,
}

#[derive(Clone)]
struct Remote {
    commands: Sender<Command>,
    /// The keys' thread, which wakes for a message.
    #[cfg(windows)]
    thread: u32,
}

impl Remote {
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
        // SAFETY: posts a message with no pointers. The thread made its
        // queue before giving out its ID.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
            PostThreadMessageW(self.thread, WM_APP, 0, 0);
        }
    }
}

impl Hotkeys {
    /// Hotkeys that never reach the system.
    #[cfg(test)]
    pub(crate) fn inert(hub: Sender<HubCommand>) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = hub;
        Self {
            bound: Arc::default(),
            paused: false,
            report: Arc::default(),
            remote: None,
            #[cfg(target_os = "linux")]
            gate: Arc::default(),
            #[cfg(target_os = "linux")]
            portal: None,
            #[cfg(target_os = "linux")]
            hub,
        }
    }

    pub fn new(hub: Sender<HubCommand>, gate: Arc<Gate>) -> Self {
        let report: Arc<Mutex<Report>> = Arc::default();
        let remote = Keys::spawn(hub.clone(), gate.clone(), report.clone());
        match &remote {
            Some(remote) => {
                let remote = remote.clone();
                gate.listen(Box::new(move || remote.send(Command::Sync)));
            }
            None => report.lock().unwrap().status = "global hotkeys unavailable".into(),
        }
        #[cfg(not(target_os = "linux"))]
        let _ = hub;
        Self {
            bound: Arc::default(),
            paused: false,
            report,
            remote,
            #[cfg(target_os = "linux")]
            gate,
            #[cfg(target_os = "linux")]
            portal: None,
            #[cfg(target_os = "linux")]
            hub,
        }
    }

    /// Hands the keys' thread the keys to hold and waits until it has them
    /// (or has let go).
    fn set_keys(&self, keys: Vec<(QuickAction, String)>) {
        let Some(remote) = &self.remote else { return };
        let (done, wait) = mpsc::channel();
        remote.send(Command::Keys(keys, done));
        // The thread answers in well under this; the window never hangs on it.
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }

    /// Lets go of every key until the next [`Self::apply`], so pressing one
    /// that is bound only reaches the window.
    pub fn pause(&mut self) {
        if !self.paused {
            self.bound.lock().unwrap().clear();
            self.set_keys(Vec::new());
            self.paused = true;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Makes the keys from `settings` the hotkeys, replacing any previous
    /// ones. They are taken from the system once the gate is on.
    pub fn apply(&mut self, settings: &AppSettings) {
        self.paused = false;
        if !settings.hotkeys_enabled {
            self.bound.lock().unwrap().clear();
            self.set_keys(Vec::new());
            self.report.lock().unwrap().status = "Hotkeys are turned off".into();
            return;
        }

        let bindings = bindings(settings);
        *self.bound.lock().unwrap() = bindings.iter().map(|(action, _)| *action).collect();
        let keys = bindings
            .iter()
            .map(|(action, key)| (*action, key.to_string()));
        self.set_keys(keys.collect());

        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && self.portal.is_none() {
            // The portal session is bound once per run; key changes apply to
            // it after a restart (some desktops let the user rebind there).
            // An action that loses its key stops working at once.
            self.portal = Some(portal::Portal::start(
                bindings
                    .iter()
                    .map(|(action, key)| (*action, portal::trigger(key)))
                    .collect(),
                self.bound.clone(),
                self.gate.clone(),
                self.hub.clone(),
            ));
        }
    }

    /// Whether every bound action had a registered shortcut on this desktop
    /// the last time the keys were taken. True until they have been.
    pub fn fully_registered(&self) -> bool {
        let report = self.report.lock().unwrap();
        if !report.tried {
            return true;
        }
        self.bound.lock().unwrap().iter().copied().all(|action| {
            #[cfg(target_os = "linux")]
            if self
                .portal
                .as_ref()
                .is_some_and(|portal| portal.is_bound(action))
            {
                return true;
            }
            // The game's keys go to its own server, so that one counts.
            #[cfg(target_os = "linux")]
            {
                let servers = report.game_servers.lock().unwrap();
                if !servers.is_empty() {
                    return servers
                        .values()
                        .all(|problems| problems.iter().all(|(failed, _)| *failed != action));
                }
            }
            report.registered.contains(&action)
        })
    }

    /// Everything known, including the desktop shortcut portal's answer.
    pub fn details(&self) -> String {
        #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
        let mut status = self.report.lock().unwrap().status.clone();
        #[cfg(target_os = "linux")]
        for (server, problems) in &*self.report.lock().unwrap().game_servers.lock().unwrap() {
            let problems = problems
                .iter()
                .map(|(action, why)| format!("{} failed: {why}", action.label().to_lowercase()))
                .collect::<Vec<_>>();
            let keys = if problems.is_empty() {
                "ready".into()
            } else {
                problems.join("; ")
            };
            status += &format!("\nIn the game (X server :{server}): {keys}");
        }
        #[cfg(target_os = "linux")]
        if let Some(portal) = &self.portal {
            return format!("{status}\nDesktop shortcuts: {}", portal.status());
        }
        status
    }
}

/// The actions to bind and their keys: quicksave and quickload always,
/// quitout when it has a key.
fn bindings(settings: &AppSettings) -> Vec<(QuickAction, &str)> {
    let mut bindings = vec![
        (QuickAction::Quicksave, settings.quicksave_key.as_str()),
        (QuickAction::Quickload, settings.quickload_key.as_str()),
    ];
    let quitout = settings.quitout_key.trim();
    if !quitout.is_empty() {
        bindings.push((QuickAction::Quitout, quitout));
    }
    bindings
}

/// The keys as the system has them. Lives on its own thread.
struct Keys {
    manager: Option<GlobalHotKeyManager>,
    /// The keys to hold while the gate is on.
    wanted: Vec<(QuickAction, String)>,
    registered: Vec<HotKey>,
    held: bool,
    /// What each registered key does, for the event handler.
    actions: Arc<Mutex<HashMap<u32, QuickAction>>>,
    unavailable: Option<String>,
    report: Arc<Mutex<Report>>,
    gate: Arc<Gate>,
    #[cfg(any(windows, target_os = "linux"))]
    hub: Sender<HubCommand>,
    /// Holding the keys on the games' own X servers, by server.
    #[cfg(target_os = "linux")]
    listeners: BTreeMap<u32, Listener>,
    /// Running while a game does (see [`Self::sync`]); 0 for none.
    #[cfg(windows)]
    timer: usize,
}

impl Keys {
    /// Starts the thread. `None` if it couldn't be started.
    fn spawn(
        hub: Sender<HubCommand>,
        gate: Arc<Gate>,
        report: Arc<Mutex<Report>>,
    ) -> Option<Remote> {
        let (commands, inbox) = mpsc::channel();
        #[cfg(windows)]
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                // Before the manager: its window belongs to this thread.
                #[cfg(windows)]
                let _ = ready.send(message_loop::start());
                Self::new(hub, gate, report).run(inbox);
            });
        if let Err(error) = thread {
            eprintln!("can't start the hotkeys thread: {error}");
            return None;
        }
        Some(Remote {
            commands,
            #[cfg(windows)]
            thread: started.recv().ok()?,
        })
    }

    fn new(hub: Sender<HubCommand>, gate: Arc<Gate>, report: Arc<Mutex<Report>>) -> Self {
        let actions: Arc<Mutex<HashMap<u32, QuickAction>>> = Arc::default();
        let (manager, unavailable) = match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let (actions, gate, hub) = (actions.clone(), gate.clone(), hub.clone());
                GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                    if event.state() != HotKeyState::Pressed {
                        return;
                    }
                    let action = actions.lock().unwrap().get(&event.id()).copied();
                    // A key still held from before the gate went off does
                    // nothing.
                    if let Some(action) = action
                        && gate.pressed()
                    {
                        let _ = hub.send(HubCommand::hotkey(action));
                    }
                }));
                (Some(manager), None)
            }
            Err(error) => (None, Some(format!("global hotkeys unavailable: {error}"))),
        };
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = hub;
        Self {
            manager,
            wanted: Vec::new(),
            registered: Vec::new(),
            held: false,
            actions,
            unavailable,
            report,
            gate,
            #[cfg(any(windows, target_os = "linux"))]
            hub,
            #[cfg(target_os = "linux")]
            listeners: BTreeMap::new(),
            #[cfg(windows)]
            timer: 0,
        }
    }

    #[cfg(not(windows))]
    fn run(mut self, inbox: Receiver<Command>) {
        for command in inbox {
            self.handle(command);
        }
    }

    #[cfg(windows)]
    fn run(mut self, inbox: Receiver<Command>) {
        message_loop::run(|| {
            for command in inbox.try_iter() {
                self.handle(command);
            }
            // Woken with no command: another window came to the front, or
            // the timer fired.
            self.sync();
        });
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Keys(wanted, done) => {
                self.set(wanted);
                let _ = done.send(());
            }
            Command::Sync => self.sync(),
        }
    }

    /// Replaces the keys to hold.
    fn set(&mut self, wanted: Vec<(QuickAction, String)>) {
        self.let_go();
        self.wanted = wanted;
        // The hook watches the keys whether or not they are held, and asks
        // the gate at each press.
        #[cfg(windows)]
        {
            let parsed = self
                .wanted
                .iter()
                .filter_map(|(action, key)| Some((key.parse::<HotKey>().ok()?, *action)))
                .collect::<Vec<_>>();
            let unwatched =
                crate::keyhook::set_bindings(self.hub.clone(), self.gate.clone(), &parsed);
            for key in unwatched {
                eprintln!("keyboard hook can't watch {key}; it works outside games only");
            }
        }
        *self.report.lock().unwrap() = Report {
            status: self.unavailable.clone().unwrap_or_else(|| self.listing()),
            ..Report::default()
        };
        self.sync();
    }

    fn listing(&self) -> String {
        self.wanted
            .iter()
            .map(|(action, key)| format!("{key} {}", action.label().to_lowercase()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Takes the keys or lets go of them, as the gate says.
    fn sync(&mut self) {
        let on = !self.wanted.is_empty() && self.gate.on();
        if on && !self.held {
            self.take();
        } else if !on && self.held {
            self.let_go();
        }
        #[cfg(target_os = "linux")]
        if self.held {
            self.listen_on_game_servers();
        }
        // Windows reports nearly every change of window, not every one. While
        // a game runs, a timer catches the rest: it only asks which window
        // is in front.
        #[cfg(windows)]
        message_loop::set_timer(
            &mut self.timer,
            !self.wanted.is_empty() && self.gate.any_game(),
        );
    }

    fn take(&mut self) {
        self.held = true;
        let mut problems = Vec::new();
        let mut taken = Vec::new();
        if let Some(manager) = &self.manager {
            for (action, key) in &self.wanted {
                let registered = key
                    .parse::<HotKey>()
                    .map_err(|error| error.to_string())
                    .and_then(|hotkey| {
                        let registered = manager.register(hotkey);
                        registered.map_err(|error| error.to_string())?;
                        Ok(hotkey)
                    });
                match registered {
                    Ok(hotkey) => {
                        self.registered.push(hotkey);
                        self.actions.lock().unwrap().insert(hotkey.id(), *action);
                        taken.push(*action);
                    }
                    Err(error) => problems.push(format!("{key}: {error}")),
                }
            }
        }
        let status = match &self.unavailable {
            Some(unavailable) => unavailable.clone(),
            None if problems.is_empty() => self.listing(),
            None => format!("some hotkeys failed: {}", problems.join("; ")),
        };
        *self.report.lock().unwrap() = Report {
            status,
            tried: true,
            registered: taken,
            #[cfg(target_os = "linux")]
            game_servers: Arc::default(),
        };
    }

    /// Takes the keys on the running games' own X servers, and lets go of
    /// them on servers no game is on any more.
    #[cfg(target_os = "linux")]
    fn listen_on_game_servers(&mut self) {
        let servers = crate::game_server::servers(&self.gate.games());
        let problems = self.report.lock().unwrap().game_servers.clone();
        self.listeners.retain(|server, _| servers.contains(server));
        problems
            .lock()
            .unwrap()
            .retain(|server, _| servers.contains(server));
        for server in servers {
            self.listeners.entry(server).or_insert_with(|| {
                // A key that isn't one is in the status already.
                let keys = self
                    .wanted
                    .iter()
                    .filter_map(|(action, key)| Some((*action, key.parse().ok()?)))
                    .collect::<Vec<_>>();
                let (gate, hub) = (self.gate.clone(), self.hub.clone());
                Listener::start(server, &keys, problems.clone(), move |action| {
                    if gate.pressed() {
                        let _ = hub.send(HubCommand::hotkey(action));
                    }
                })
            });
        }
    }

    /// Gives every key back to the system.
    fn let_go(&mut self) {
        if let Some(manager) = &self.manager {
            let _ = manager.unregister_all(&self.registered);
        }
        // Each lets go as it is dropped.
        #[cfg(target_os = "linux")]
        self.listeners.clear();
        self.registered.clear();
        self.actions.lock().unwrap().clear();
        self.held = false;
    }
}

/// The keys' thread on Windows: `RegisterHotKey` delivers to the thread that
/// made the manager's window, through its message loop.
#[cfg(windows)]
mod message_loop {
    use crate::focus;
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::HWND,
        System::Threading::GetCurrentThreadId,
        UI::{
            Accessibility::HWINEVENTHOOK,
            WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, KillTimer, MSG, PM_NOREMOVE, PeekMessageW,
                PostThreadMessageW, SetTimer, TranslateMessage, WM_APP, WM_TIMER, WM_USER,
            },
        },
    };

    /// How often the window in front is checked while a game runs.
    const CHECK_MS: u32 = 1000;

    /// Makes this thread's message queue and returns the thread's ID, for
    /// [`PostThreadMessageW`].
    pub fn start() -> u32 {
        // SAFETY: `msg` is a valid out-pointer; asking for a message makes
        // the queue.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            GetCurrentThreadId()
        }
    }

    /// Runs the loop for good, calling `woken` for each message meant for
    /// the thread itself: a command, a change of window or the timer.
    pub fn run(mut woken: impl FnMut()) {
        focus::windows::watch(Some(foreground_changed));
        // SAFETY: the standard message loop; `msg` is a valid out-pointer.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.hwnd.is_null() && (msg.message == WM_APP || msg.message == WM_TIMER) {
                    woken();
                } else {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    /// Called from inside `GetMessageW`, which doesn't return for it.
    unsafe extern "system" fn foreground_changed(
        _hook: HWINEVENTHOOK,
        _event: u32,
        _window: HWND,
        _object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        // SAFETY: posts a message with no pointers to this thread.
        unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP, 0, 0) };
    }

    /// Starts or stops this thread's timer; `timer` is its ID, 0 for none.
    pub fn set_timer(timer: &mut usize, run: bool) {
        if run == (*timer != 0) {
            return;
        }
        // SAFETY: a timer with no window belongs to the calling thread,
        // which is the one that stops it.
        unsafe {
            if run {
                *timer = SetTimer(null_mut(), 0, CHECK_MS, None);
            } else {
                KillTimer(null_mut(), *timer);
                *timer = 0;
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use crate::{
        APP_ID,
        focus::Gate,
        hub::{HubCommand, QuickAction},
    };
    use ashpd::desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::StreamExt;
    use std::sync::{Arc, Mutex, mpsc::Sender};

    pub struct Portal {
        status: Arc<Mutex<Status>>,
    }

    struct Status {
        message: String,
        bound: Vec<QuickAction>,
    }

    impl Portal {
        /// Asks the desktop for `bindings`. A shortcut only does something
        /// while its action is in `active` and `gate` is on: the desktop
        /// keeps the keys for the whole session.
        pub fn start(
            bindings: Vec<(QuickAction, String)>,
            active: Arc<Mutex<Vec<QuickAction>>>,
            gate: Arc<Gate>,
            hub: Sender<HubCommand>,
        ) -> Self {
            let status = Arc::new(Mutex::new(Status {
                message: "connecting".into(),
                bound: Vec::new(),
            }));
            let thread_status = status.clone();
            let _ = std::thread::Builder::new()
                .name("portal".into())
                .spawn(move || {
                    let result = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build();
                    let message = match result {
                        Ok(runtime) => {
                            let run = run(&bindings, &active, &gate, &hub, &thread_status);
                            match runtime.block_on(run) {
                                Ok(()) => "disconnected".into(),
                                Err(ashpd::Error::PortalNotFound(_)) => {
                                    "not offered by this desktop".into()
                                }
                                Err(error) => format!("unavailable ({error})"),
                            }
                        }
                        Err(error) => format!("unavailable ({error})"),
                    };
                    *thread_status.lock().unwrap() = Status {
                        message,
                        bound: Vec::new(),
                    };
                });
            Self { status }
        }

        pub fn status(&self) -> String {
            self.status.lock().unwrap().message.clone()
        }

        pub fn is_bound(&self, action: QuickAction) -> bool {
            self.status.lock().unwrap().bound.contains(&action)
        }
    }

    async fn run(
        bindings: &[(QuickAction, String)],
        active: &Mutex<Vec<QuickAction>>,
        gate: &Gate,
        hub: &Sender<HubCommand>,
        status: &Mutex<Status>,
    ) -> ashpd::Result<()> {
        // Without this the portal names the shortcuts after whatever process
        // launched us (Phase 0 finding); with it they belong to this app.
        if let Ok(app_id) = APP_ID.parse() {
            let _ = ashpd::register_host_app(app_id).await;
        }
        let portal = GlobalShortcuts::new().await?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await?;
        let shortcuts = bindings
            .iter()
            .map(|(action, trigger)| {
                NewShortcut::new(id(*action), action.label()).preferred_trigger(trigger.as_str())
            })
            .collect::<Vec<_>>();
        let bound = portal
            .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
            .await?
            .response()?;
        let described = bound
            .shortcuts()
            .iter()
            .map(|shortcut| match shortcut.trigger_description() {
                "" => format!(
                    "{} (bind it in your desktop's shortcut settings)",
                    shortcut.description()
                ),
                keys => format!("{} = {keys}", shortcut.description()),
            })
            .collect::<Vec<_>>();
        let mut activated = portal.receive_activated().await?;
        *status.lock().unwrap() = Status {
            message: if described.is_empty() {
                "not bound (the request was declined)".into()
            } else {
                described.join(", ")
            },
            bound: bound
                .shortcuts()
                .iter()
                .filter(|shortcut| !shortcut.trigger_description().is_empty())
                .filter_map(|shortcut| action(shortcut.id()))
                .collect(),
        };
        while let Some(event) = activated.next().await {
            let action = action(event.shortcut_id());
            if let Some(action) = action.filter(|action| active.lock().unwrap().contains(action))
                && gate.pressed()
            {
                let _ = hub.send(HubCommand::hotkey(action));
            }
        }
        Ok(())
    }

    fn id(action: QuickAction) -> &'static str {
        match action {
            QuickAction::Quicksave => "quicksave",
            QuickAction::Quickload => "quickload",
            QuickAction::Quitout => "quitout",
        }
    }

    fn action(id: &str) -> Option<QuickAction> {
        match id {
            "quicksave" => Some(QuickAction::Quicksave),
            "quickload" => Some(QuickAction::Quickload),
            "quitout" => Some(QuickAction::Quitout),
            _ => None,
        }
    }

    /// `Ctrl+Shift+F5` → the shortcuts-spec form `CTRL+SHIFT+F5`.
    pub fn trigger(key: &str) -> String {
        key.split('+')
            .map(|part| {
                let part = part.trim();
                match part.to_ascii_uppercase().as_str() {
                    "CTRL" | "CONTROL" => "CTRL".to_string(),
                    "ALT" | "OPTION" => "ALT".to_string(),
                    "SHIFT" => "SHIFT".to_string(),
                    "SUPER" | "META" | "CMD" | "COMMAND" => "LOGO".to_string(),
                    _ => {
                        if let Some(key) = part.strip_prefix("Numpad") {
                            return format!("KP_{key}");
                        }
                        part.strip_prefix("Key")
                            .or_else(|| part.strip_prefix("Digit"))
                            .map(str::to_ascii_lowercase)
                            .unwrap_or_else(|| part.to_string())
                    }
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn converts_to_portal_triggers() {
            assert_eq!(super::trigger("F5"), "F5");
            assert_eq!(super::trigger("Ctrl+Shift+KeyQ"), "CTRL+SHIFT+q");
            assert_eq!(super::trigger("super+Digit1"), "LOGO+1");
            assert_eq!(super::trigger("Ctrl+Numpad5"), "CTRL+KP_5");
            assert_eq!(super::trigger("Ctrl+NumpadAdd"), "CTRL+KP_Add");
        }
    }
}
