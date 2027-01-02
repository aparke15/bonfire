//! Bonfire desktop app.
//!
//! One process owns the tray icon, global hotkeys and auto-backup (the
//! [`hub`]); the window is a view onto it that can close and reopen.
//! Window lifecycle (from the Phase 0 tray spike):
//! - Linux: Wayland can't hide a window, so closing really closes it and the
//!   tray opens a new one (eframe supports repeated `run_native` calls).
//! - Windows: closing hides the window; the tray needs the event loop to keep
//!   running.

pub mod app;
pub mod app_config;
pub mod autostart;
#[cfg(target_os = "linux")]
mod color_scheme;
mod elevation;
mod file_manager;
pub mod focus;
mod fonts;
pub mod game_art;
#[cfg(target_os = "linux")]
mod game_server;
pub mod hotkeys;
pub mod hub;
pub mod icons;
pub mod instance;
mod jobs;
#[cfg(windows)]
mod keyhook;
pub mod notify;
mod numpad;
pub mod overlay;
#[cfg(test)]
mod test_support;
pub mod theme;
mod theme_settings;
pub mod tray;

use eframe::egui;
use savecore::{Context, SettingsOverrides};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
};

pub const APP_NAME: &str = "Bonfire";
pub const APP_SUBTITLE: &str = "Soulslike Save Hub";
pub const APP_TAGLINE: &str = "You can rest here a while.";

/// Desktop/portal application ID. Matches the window's Wayland app ID and
/// the `.desktop` file name, so shortcut bindings and notifications are
/// attributed to the app. Still the app's first name, Soft Souls Saver:
/// changing it would drop users' shortcut bindings and autostart entries.
pub const APP_ID: &str = "io.github.aparke15.SoftSoulsSaver";

/// The activity log file, in the data directory next to `backups/`.
pub const LOG_FILE_NAME: &str = "saveui.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Show,
    Quit,
}

/// State shared by the window, tray, hub and instance listener.
#[derive(Clone, Default)]
pub struct Shared {
    /// The open window's egui context, to wake it from other threads.
    pub ctx: Arc<Mutex<Option<egui::Context>>>,
    pub quitting: Arc<AtomicBool>,
    /// A tray host is showing our icon, so closing the window can keep the
    /// app running.
    pub tray_available: Arc<AtomicBool>,
    /// The desktop asks for light windows, where egui can't tell by itself
    /// (Linux; see `color_scheme`).
    pub prefers_light: Arc<AtomicBool>,
}

impl Shared {
    pub fn wake(&self) {
        if let Some(ctx) = self.ctx.lock().unwrap().as_ref() {
            ctx.request_repaint();
        }
    }
}

/// Everything a window needs; kept alive across window reopenings.
struct Runtime {
    hub: hub::Hub,
    shared: Shared,
    window_commands: Rc<RefCell<Receiver<WindowCommand>>>,
    window_sender: mpsc::Sender<WindowCommand>,
    hotkeys: Rc<RefCell<hotkeys::Hotkeys>>,
    startup_error: Option<String>,
}

pub fn run() -> anyhow::Result<()> {
    run_in(savecore::Environment::from_process)
}

/// [`run`] on the host `read_environment` describes, asked again whenever
/// the settings are reread. With a made-up one the app has config, data and save
/// folders of its own, apart from an installed copy's (see the `sandbox`
/// example).
pub fn run_in(
    read_environment: impl Fn() -> savecore::Environment + Send + 'static,
) -> anyhow::Result<()> {
    let minimized_flag = std::env::args().any(|arg| arg == autostart::MINIMIZED_FLAG);
    let (window_sender, window_commands) = mpsc::channel();
    let shared = Shared::default();

    // Built once, for the instance lock and the settings here and then as the
    // hub's first context.
    let environment = read_environment();
    let _instance = match &environment.data_dir {
        Some(dir) => {
            let sender = window_sender.clone();
            let wake = shared.clone();
            match instance::acquire(dir, elevation::app_is_admin(), move |request| {
                let command = match request {
                    instance::Request::Show => WindowCommand::Show,
                    instance::Request::Quit => {
                        // Keeps closing from hiding the window in the tray.
                        wake.quitting.store(true, Ordering::SeqCst);
                        WindowCommand::Quit
                    }
                };
                let _ = sender.send(command);
                wake.wake();
            })? {
                instance::Instance::Secondary => return Ok(()),
                instance::Instance::Primary(guard) => Some(guard),
            }
        }
        None => None,
    };

    let context = Context::load_with(SettingsOverrides::default(), &environment);
    let config_path = environment.config_path();
    let (settings, settings_error) = app_config::load_app_settings(config_path.as_deref());
    let context_error = context.as_ref().err().map(|error| format!("{error:#}"));
    let startup_error = context_error.or(settings_error);

    let hub = hub::Hub::start(
        settings.clone(),
        config_path,
        context,
        Box::new(move || Context::load_with(SettingsOverrides::default(), &read_environment())),
    );
    let log_path = environment.data_dir.map(|dir| dir.join(LOG_FILE_NAME));
    if let Some(path) = &log_path {
        match hub.set_log_file(path) {
            Ok(()) => hub.log(
                hub::LogLevel::Info,
                format!("{APP_NAME} {} started", env!("CARGO_PKG_VERSION")),
            ),
            Err(error) => eprintln!("can't write the log file {path}: {error}"),
        }
    }
    if settings.start_on_login
        && let Err(error) = autostart::refresh()
    {
        hub.log(
            hub::LogLevel::Error,
            format!("couldn't update the start on login entry: {error:#}"),
        );
    }
    {
        let wake = shared.clone();
        hub.set_repaint(Some(Box::new(move || wake.wake())));
    }
    #[cfg(target_os = "linux")]
    color_scheme::watch(shared.clone());
    #[cfg(target_os = "linux")]
    let _tray = tray::spawn(window_sender.clone(), hub.sender(), shared.clone());

    let hotkeys = Rc::new(RefCell::new(hotkeys::Hotkeys::new(
        hub.sender(),
        hub.gate.clone(),
    )));
    hotkeys.borrow_mut().apply(&settings);

    let runtime = Runtime {
        hub: hub.clone(),
        shared,
        window_commands: Rc::new(RefCell::new(window_commands)),
        window_sender,
        hotkeys,
        startup_error,
    };
    let start_hidden = minimized_flag || settings.start_minimized;
    let outcome = run_windows(&runtime, start_hidden);
    hub.shutdown();
    outcome
}

#[cfg(not(windows))]
fn run_windows(runtime: &Runtime, start_hidden: bool) -> anyhow::Result<()> {
    // Starting hidden only makes sense with a tray icon to bring it back.
    let mut show =
        !start_hidden || !wait_for_tray(&runtime.shared, std::time::Duration::from_secs(3));
    let mut first = true;
    runtime.hub.set_window_shown(show);
    // Only a window opened now can use the context the hub just built; one
    // opened later from the tray rebuilds it.
    let mut fresh_context = show;
    loop {
        if show {
            open_window(runtime, true, first, fresh_context)?;
            first = false;
        }
        fresh_context = false;
        if runtime.shared.quitting.load(Ordering::SeqCst) {
            return Ok(());
        }
        // Started in the tray, no window has been closed yet.
        let close_to_tray = runtime.hub.settings.lock().unwrap().close_to_tray;
        let stay = close_to_tray && runtime.shared.tray_available.load(Ordering::SeqCst);
        if show && !stay {
            return Ok(());
        }
        let next = runtime.window_commands.borrow().recv();
        match next {
            Ok(WindowCommand::Show) => show = true,
            Ok(WindowCommand::Quit) | Err(_) => return Ok(()),
        }
    }
}

#[cfg(windows)]
fn run_windows(runtime: &Runtime, start_hidden: bool) -> anyhow::Result<()> {
    // The window is made at once, even when hidden, so its first refresh
    // can use the context the hub just built.
    open_window(runtime, !start_hidden, true, true)
}

#[cfg(not(windows))]
fn wait_for_tray(shared: &Shared, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if shared.tray_available.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// `fresh_context`: the hub built its context just before this window
/// opened, so the window's first refresh needn't build it again.
fn open_window(
    runtime: &Runtime,
    visible: bool,
    first: bool,
    fresh_context: bool,
) -> anyhow::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/icon-128.png"))
        .expect("the window icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{APP_NAME} - {APP_SUBTITLE}"))
            .with_app_id(APP_ID)
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_icon(icon)
            .with_visible(visible),
        #[cfg(windows)]
        event_loop_builder: Some(Box::new(numpad::watch)),
        // The window gets the app's own, shared with the overlay (`fonts`).
        system_font_fallback: false,
        ..Default::default()
    };
    let deps = app::AppDeps {
        hub: runtime.hub.clone(),
        shared: runtime.shared.clone(),
        window_commands: runtime.window_commands.clone(),
        window_sender: runtime.window_sender.clone(),
        hotkeys: runtime.hotkeys.clone(),
        startup_error: if first {
            runtime.startup_error.clone()
        } else {
            None
        },
        fresh_context,
    };
    runtime.hub.set_window_shown(visible);
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::SaveUiApp::new(cc, deps)))),
    );
    *runtime.shared.ctx.lock().unwrap() = None;
    runtime.hub.set_window_shown(false);
    result.map_err(|error| anyhow::anyhow!("window failed: {error}"))
}
