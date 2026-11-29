//! Phase 0: which global-hotkey backend actually fires while a fullscreen game has focus?
//!
//!   cargo run --bin hotkey
//!
//! Registers the same two actions through every backend available on this platform and logs
//! each activation with the backend that delivered it:
//!
//! - `global-hotkey` crate: Win32 RegisterHotKey on Windows, XGrabKey on X11. On a Wayland
//!   session this still connects to XWayland via $DISPLAY, so it may fire while an XWayland
//!   window (most Proton games) has focus. That is the main thing to find out.
//! - xdg-desktop-portal GlobalShortcuts (Linux): the Wayland-native path. KDE and GNOME show a
//!   dialog to confirm the binding. Hyprland ignores the preferred trigger; bind it yourself in
//!   hyprland.conf, e.g.
//!     bind = , F5, global, soft-souls-spike:quicksave
//!     bind = , F9, global, soft-souls-spike:quickload
//!   (the app-id half depends on how the portal identifies this process; `hyprctl globalshortcuts`
//!   lists the registered names).
//!
//! Default keys: F5 = quicksave, F9 = quickload. Leave this window in the background, focus the
//! game, press the keys, then come back and read the log.

use eframe::egui;
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey},
};
use std::{
    sync::mpsc::{self, Receiver},
    time::Instant,
};

struct LogLine {
    at: f32,
    text: String,
}

struct App {
    started: Instant,
    rx: Receiver<String>,
    log: Vec<LogLine>,
    // Keep the manager alive or the grabs are released.
    _manager: Option<GlobalHotKeyManager>,
    quicksave_id: u32,
    quickload_id: u32,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.state() != HotKeyState::Pressed {
                continue;
            }
            let action = if event.id() == self.quicksave_id {
                "quicksave"
            } else if event.id() == self.quickload_id {
                "quickload"
            } else {
                "unknown"
            };
            self.push(format!("[global-hotkey] {action}"));
        }
        while let Ok(line) = self.rx.try_recv() {
            self.push(line);
        }
        // Keep polling the channels even while unfocused.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Hotkey spike");
            ui.label("F5 = quicksave, F9 = quickload. Focus the game and press them.");
            ui.label(format!(
                "Session: {}",
                std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into())
            ));
            ui.separator();
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for line in &self.log {
                    ui.monospace(format!("{:>8.2}s  {}", line.at, line.text));
                }
            });
        });
    }
}

impl App {
    fn push(&mut self, text: String) {
        println!("{text}");
        self.log.push(LogLine {
            at: self.started.elapsed().as_secs_f32(),
            text,
        });
    }
}

fn main() -> eframe::Result {
    let (tx, rx) = mpsc::channel();
    let quicksave = HotKey::new(None, Code::F5);
    let quickload = HotKey::new(None, Code::F9);

    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => match manager.register_all(&[quicksave, quickload]) {
            Ok(()) => {
                let _ = tx.send("[global-hotkey] registered F5, F9".into());
                Some(manager)
            }
            Err(error) => {
                let _ = tx.send(format!("[global-hotkey] register failed: {error}"));
                None
            }
        },
        Err(error) => {
            let _ = tx.send(format!("[global-hotkey] unavailable: {error}"));
            None
        }
    };

    #[cfg(target_os = "linux")]
    portal::spawn(tx.clone());
    #[cfg(not(target_os = "linux"))]
    drop(tx);

    let app = App {
        started: Instant::now(),
        rx,
        log: Vec::new(),
        _manager: manager,
        quicksave_id: quicksave.id(),
        quickload_id: quickload.id(),
    };

    eframe::run_native(
        "soft-souls hotkey spike",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([560.0, 420.0])
                .with_app_id("soft-souls-spike"),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(app))),
    )
}

#[cfg(target_os = "linux")]
mod portal {
    use std::sync::mpsc::Sender;
    use ashpd::desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::StreamExt;

    pub fn spawn(tx: Sender<String>) {
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = tx.send(format!("[portal] tokio failed: {error}"));
                    return;
                }
            };
            if let Err(error) = runtime.block_on(run(&tx)) {
                let _ = tx.send(format!("[portal] unavailable: {error}"));
            }
        });
    }

    async fn run(tx: &Sender<String>) -> ashpd::Result<()> {
        let portal = GlobalShortcuts::new().await?;
        let _ = tx.send(format!("[portal] GlobalShortcuts version {}", portal.version()));
        let session = portal.create_session(CreateSessionOptions::default()).await?;
        let shortcuts = [
            NewShortcut::new("quicksave", "Quicksave").preferred_trigger("F5"),
            NewShortcut::new("quickload", "Quickload").preferred_trigger("F9"),
        ];
        let bound = portal
            .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
            .await?
            .response()?;
        for shortcut in bound.shortcuts() {
            let _ = tx.send(format!(
                "[portal] bound {} -> '{}'",
                shortcut.id(),
                shortcut.trigger_description()
            ));
        }
        if bound.shortcuts().is_empty() {
            let _ = tx.send("[portal] bound nothing (dialog cancelled, or compositor needs manual binding)".into());
        }

        let mut activated = portal.receive_activated().await?;
        while let Some(event) = activated.next().await {
            let _ = tx.send(format!("[portal] {}", event.shortcut_id()));
        }
        Ok(())
    }
}
