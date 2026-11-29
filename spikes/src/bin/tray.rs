//! Phase 0: close-to-tray with egui/eframe.
//!
//!   cargo run --bin tray -- hide     # strategy A: closing hides the window (ViewportCommand::Visible)
//!   cargo run --bin tray -- reopen   # strategy B: closing really closes it; the tray reopens it
//!                                    #   with a fresh eframe::run_native call (Linux only here)
//!
//! Then: close the window with the title-bar X / your compositor's close key, confirm the process
//! is still running and the tray icon is visible, use the tray menu "Show" (or left-click the
//! icon) to bring the window back, and finally "Quit" from the tray.
//!
//! Wayland has no protocol for hiding a toplevel, so strategy A is expected to fail there
//! (winit ignores Visible(false) on Wayland). Strategy B is the Wayland fallback.
//!
//! Tray backends: Linux uses `ksni` (StatusNotifierItem over D-Bus, no GTK or libappindicator
//! needed; requires a tray host such as KDE, waybar's tray module, or the GNOME AppIndicator
//! extension). Windows uses `tray-icon`, and only strategy A, because the Win32 tray needs the
//! event loop to keep pumping while the window is gone.

use eframe::egui;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hide,
    Reopen,
}

#[derive(Debug, Clone, Copy)]
enum Cmd {
    Show,
    Quit,
}

/// Shared between the tray thread and the UI so a tray click can wake a hidden/idle window.
#[derive(Clone, Default)]
struct Shared {
    ctx: Arc<Mutex<Option<egui::Context>>>,
    quitting: Arc<AtomicBool>,
}

impl Shared {
    fn wake(&self) {
        if let Some(ctx) = self.ctx.lock().unwrap().as_ref() {
            ctx.request_repaint();
        }
    }
}

struct App {
    mode: Mode,
    rx: Arc<Mutex<Receiver<Cmd>>>,
    shared: Shared,
    opened: u32,
    hidden: bool,
    #[cfg(windows)]
    _tray: Option<tray_icon::TrayIcon>,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(cmd) = self.rx.lock().unwrap().try_recv() {
            println!("ui got {cmd:?}");
            match cmd {
                Cmd::Show => {
                    self.hidden = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Cmd::Quit => {
                    self.shared.quitting.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && self.mode == Mode::Hide && !self.shared.quitting.load(Ordering::SeqCst) {
            println!("close requested -> hiding");
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden = true;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Tray spike");
            ui.label(format!("Mode: {:?}", self.mode));
            ui.label(format!("Window opened {} time(s) in this process", self.opened));
            ui.label(format!(
                "Session: {}",
                std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into())
            ));
            ui.label("Close this window, then use the tray icon to bring it back.");
            if self.hidden {
                ui.label("(the app thinks it is hidden right now)");
            }
            if ui.button("Quit").clicked() {
                self.shared.quitting.store(true, Ordering::SeqCst);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

fn main() -> anyhow::Result<()> {
    let mode = match std::env::args().nth(1).as_deref() {
        Some("reopen") => Mode::Reopen,
        Some("hide") | None => Mode::Hide,
        Some(other) => anyhow::bail!("unknown mode '{other}', expected hide or reopen"),
    };
    #[cfg(windows)]
    if mode == Mode::Reopen {
        anyhow::bail!("reopen mode is Linux-only in this spike");
    }

    let (tx, rx) = mpsc::channel();
    let rx = Arc::new(Mutex::new(rx));
    let shared = Shared::default();

    #[cfg(target_os = "linux")]
    let _tray = linux_tray::spawn(tx.clone(), shared.clone())?;

    let mut opened = 0;
    loop {
        opened += 1;
        println!("opening window (#{opened})");
        let rx_for_app = rx.clone();
        let shared_for_app = shared.clone();
        #[cfg(windows)]
        let tx_for_app = tx.clone();

        eframe::run_native(
            "soft-souls tray spike",
            eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size([460.0, 240.0])
                    .with_app_id("soft-souls-spike"),
                ..Default::default()
            },
            Box::new(move |cc| {
                *shared_for_app.ctx.lock().unwrap() = Some(cc.egui_ctx.clone());
                Ok(Box::new(App {
                    mode,
                    rx: rx_for_app,
                    shared: shared_for_app.clone(),
                    opened,
                    hidden: false,
                    #[cfg(windows)]
                    _tray: windows_tray::build(tx_for_app, shared_for_app),
                }))
            }),
        )
        .map_err(|error| anyhow::anyhow!("eframe: {error}"))?;
        *shared.ctx.lock().unwrap() = None;
        println!("window closed");

        if mode == Mode::Hide || shared.quitting.load(Ordering::SeqCst) {
            break;
        }

        println!("process still alive; waiting for the tray");
        let next = rx.lock().unwrap().recv();
        match next {
            Ok(Cmd::Show) => continue,
            Ok(Cmd::Quit) | Err(_) => break,
        }
    }

    drop(tx);
    println!("exiting");
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux_tray {
    use super::{Cmd, Sender, Shared};
    use ksni::blocking::TrayMethods;

    struct Tray {
        tx: Sender<Cmd>,
        shared: Shared,
    }

    impl Tray {
        fn send(&self, cmd: Cmd) {
            println!("tray sent {cmd:?}");
            let _ = self.tx.send(cmd);
            self.shared.wake();
        }
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "soft-souls-spike".into()
        }
        fn title(&self) -> String {
            "Soft Souls Saver (spike)".into()
        }
        fn icon_name(&self) -> String {
            "document-save".into()
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(Cmd::Show);
        }
        fn watcher_online(&self) {
            println!("tray host (StatusNotifierWatcher) is online");
        }
        fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
            println!("tray host offline: {reason:?}");
            true
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            vec![
                StandardItem {
                    label: "Show".into(),
                    activate: Box::new(|tray: &mut Self| tray.send(Cmd::Show)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Quit".into(),
                    activate: Box::new(|tray: &mut Self| {
                        tray.shared.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
                        tray.send(Cmd::Quit);
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub fn spawn(tx: Sender<Cmd>, shared: Shared) -> anyhow::Result<ksni::blocking::Handle<impl ksni::Tray>> {
        // assume_sni_available: start even if no tray host is running yet, so we can report it.
        Tray { tx, shared }
            .assume_sni_available(true)
            .spawn()
            .map_err(|error| anyhow::anyhow!("ksni: {error}"))
    }
}

#[cfg(windows)]
mod windows_tray {
    use super::{Cmd, Sender, Shared};
    use tray_icon::{
        MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    pub fn build(tx: Sender<Cmd>, shared: Shared) -> Option<TrayIcon> {
        let menu = Menu::new();
        let show = MenuItem::new("Show", true, None);
        let quit = MenuItem::new("Quit", true, None);
        menu.append(&show).ok()?;
        menu.append(&quit).ok()?;
        let (show_id, quit_id) = (show.id().clone(), quit.id().clone());

        let menu_tx = tx.clone();
        let menu_shared = shared.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let cmd = if event.id == show_id {
                Cmd::Show
            } else if event.id == quit_id {
                menu_shared.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
                Cmd::Quit
            } else {
                return;
            };
            let _ = menu_tx.send(cmd);
            menu_shared.wake();
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // Click fires for both press and release; act on release only.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx.send(Cmd::Show);
                shared.wake();
            }
        }));

        // Solid placeholder icon; real art comes later.
        let rgba = [0x30u8, 0x80, 0xd0, 0xff].repeat(32 * 32);
        let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).ok()?;
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click = Show, right click = menu (the Windows convention).
            .with_menu_on_left_click(false)
            .with_tooltip("Soft Souls Saver (spike)")
            .with_icon(icon)
            .build()
            .map_err(|error| eprintln!("tray-icon: {error}"))
            .ok()
    }
}
