//! Global hotkeys for quicksave, quickload and (when bound) instant quitout.
//!
//! - `global-hotkey`: `RegisterHotKey` on Windows, an X11 key grab on Linux.
//!   On a Wayland desktop that grab goes through XWayland, which still fires
//!   while a Proton game (an XWayland window) has focus — confirmed on sway
//!   in Phase 0.
//! - On Wayland, the desktop's GlobalShortcuts portal as well, where it
//!   exists (KDE, GNOME, Hyprland). Some desktops ask the user to confirm or
//!   bind the keys themselves; Hyprland ignores the suggested keys.
//!
//! - On Windows, a low-level keyboard hook as well ([`crate::keyhook`]), for
//!   games that switch `RegisterHotKey` hotkeys off while focused.
//!
//! All deliver to the hub, which drops the duplicate when several fire.
//! `GlobalHotKeyManager` must live on the main thread (Windows needs the
//! thread's message loop), so this type is not `Send`.

use crate::{
    app_config::AppSettings,
    hub::{HubCommand, QuickAction},
};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc::Sender},
};

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<HotKey>,
    /// The actions with a key in the settings; none while hotkeys are off or
    /// paused.
    bound: Arc<Mutex<Vec<QuickAction>>>,
    paused: bool,
    actions: Arc<Mutex<HashMap<u32, QuickAction>>>,
    status: String,
    #[cfg(target_os = "linux")]
    portal: Option<portal::Portal>,
    hub: Sender<HubCommand>,
}

impl Hotkeys {
    /// Hotkeys that never reach the system.
    #[cfg(test)]
    pub(crate) fn inert(hub: Sender<HubCommand>) -> Self {
        Self {
            manager: None,
            registered: Vec::new(),
            bound: Arc::default(),
            paused: false,
            actions: Arc::default(),
            status: String::new(),
            #[cfg(target_os = "linux")]
            portal: None,
            hub,
        }
    }

    pub fn new(hub: Sender<HubCommand>) -> Self {
        let actions: Arc<Mutex<HashMap<u32, QuickAction>>> = Arc::default();
        let (manager, status) = match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let actions = actions.clone();
                let hub = hub.clone();
                GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                    if event.state() != HotKeyState::Pressed {
                        return;
                    }
                    if let Some(action) = actions.lock().unwrap().get(&event.id()).copied() {
                        let _ = hub.send(HubCommand::quick(action));
                    }
                }));
                (Some(manager), String::new())
            }
            Err(error) => (None, format!("global hotkeys unavailable: {error}")),
        };
        Self {
            manager,
            registered: Vec::new(),
            bound: Arc::default(),
            paused: false,
            actions,
            status,
            #[cfg(target_os = "linux")]
            portal: None,
            hub,
        }
    }

    /// Lets go of every key.
    fn release(&mut self) {
        if let Some(manager) = &self.manager {
            let _ = manager.unregister_all(&self.registered);
        }
        self.registered.clear();
        self.bound.lock().unwrap().clear();
        self.actions.lock().unwrap().clear();
        #[cfg(windows)]
        crate::keyhook::set_bindings(self.hub.clone(), &[]);
    }

    /// Lets go of every key until the next [`Self::apply`], so pressing one
    /// that is bound only reaches the window.
    pub fn pause(&mut self) {
        if !self.paused {
            self.release();
            self.paused = true;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Registers the keys from `settings`, replacing any previous ones.
    pub fn apply(&mut self, settings: &AppSettings) {
        self.release();
        self.paused = false;
        if !settings.hotkeys_enabled {
            self.status = "Hotkeys are turned off".into();
            return;
        }

        let bindings = bindings(settings);
        *self.bound.lock().unwrap() = bindings.iter().map(|(action, _)| *action).collect();
        let mut problems = Vec::new();
        if let Some(manager) = &self.manager {
            for &(action, key) in &bindings {
                match key.parse::<HotKey>() {
                    Ok(hotkey) => match manager.register(hotkey) {
                        Ok(()) => {
                            self.registered.push(hotkey);
                            self.actions.lock().unwrap().insert(hotkey.id(), action);
                        }
                        Err(error) => problems.push(format!("{key}: {error}")),
                    },
                    Err(error) => problems.push(format!("{key}: {error}")),
                }
            }
            #[cfg(windows)]
            {
                let parsed = bindings
                    .iter()
                    .filter_map(|(action, key)| Some((key.parse::<HotKey>().ok()?, *action)))
                    .collect::<Vec<_>>();
                for key in crate::keyhook::set_bindings(self.hub.clone(), &parsed) {
                    eprintln!("keyboard hook can't watch {key}; it works outside games only");
                }
            }
            self.status = if problems.is_empty() {
                bindings
                    .iter()
                    .map(|(action, key)| format!("{key} {}", action.label().to_lowercase()))
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                format!("some hotkeys failed: {}", problems.join("; "))
            };
        }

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
                self.hub.clone(),
            ));
        }
    }

    /// Whether every bound action has a registered shortcut on this desktop.
    pub fn fully_registered(&self) -> bool {
        let actions = self.actions.lock().unwrap();
        self.bound.lock().unwrap().iter().copied().all(|action| {
            #[cfg(target_os = "linux")]
            if self
                .portal
                .as_ref()
                .is_some_and(|portal| portal.is_bound(action))
            {
                return true;
            }
            actions.values().any(|registered| *registered == action)
        })
    }

    /// Everything known, including the desktop shortcut portal's answer.
    pub fn details(&self) -> String {
        #[cfg(target_os = "linux")]
        if let Some(portal) = &self.portal {
            return format!("{}\nDesktop shortcuts: {}", self.status, portal.status());
        }
        self.status.clone()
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

#[cfg(target_os = "linux")]
mod portal {
    use crate::{
        APP_ID,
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
        /// while its action is in `active`.
        pub fn start(
            bindings: Vec<(QuickAction, String)>,
            active: Arc<Mutex<Vec<QuickAction>>>,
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
                            match runtime.block_on(run(&bindings, &active, &hub, &thread_status)) {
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
            if let Some(action) = action.filter(|action| active.lock().unwrap().contains(action)) {
                let _ = hub.send(HubCommand::quick(action));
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
