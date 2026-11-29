//! The tray icon. Linux uses `ksni` (StatusNotifierItem over D-Bus: KDE,
//! waybar's tray, GNOME with the AppIndicator extension), so there is no GTK
//! or libappindicator dependency. Windows uses `tray-icon`, which has to be
//! built on the main thread inside the event loop.

use crate::{
    Shared, WindowCommand,
    hub::{HubCommand, QuickAction},
};
use std::sync::mpsc::Sender;

#[cfg(target_os = "linux")]
pub use linux::spawn;
#[cfg(windows)]
pub use windows::build;

/// 32×32 RGBA icon: a save-slot square with a lighter "flask" bar. Real art
/// comes with the Phase 6 app icon.
pub fn icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32u32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let edge = x < 2 || y < 2 || x >= size - 2 || y >= size - 2;
            let bar = (8..24).contains(&x) && (18..24).contains(&y);
            let rgba = if edge {
                [0x1c, 0x2a, 0x3a, 0xff]
            } else if bar {
                [0xe8, 0xb0, 0x4a, 0xff]
            } else {
                [0x34, 0x6c, 0xa8, 0xff]
            };
            pixels.extend_from_slice(&rgba);
        }
    }
    (pixels, size, size)
}

#[derive(Clone)]
struct Targets {
    window: Sender<WindowCommand>,
    hub: Sender<HubCommand>,
    shared: Shared,
}

impl Targets {
    fn window(&self, command: WindowCommand) {
        if command == WindowCommand::Quit {
            self.shared
                .quitting
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = self.window.send(command);
        self.shared.wake();
    }

    fn quick(&self, action: QuickAction) {
        let _ = self.hub.send(HubCommand::Quick(action));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{QuickAction, Shared, Targets, WindowCommand};
    use crate::{APP_ID, hub::HubCommand};
    use ksni::blocking::TrayMethods;
    use std::sync::{atomic::Ordering, mpsc::Sender};

    struct Tray(Targets);

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            APP_ID.into()
        }
        fn title(&self) -> String {
            "Soft Souls Saver".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let (rgba, width, height) = super::icon_rgba();
            // SNI wants ARGB in network byte order.
            let data = rgba
                .chunks_exact(4)
                .flat_map(|p| [p[3], p[0], p[1], p[2]])
                .collect();
            vec![ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            }]
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            self.0.window(WindowCommand::Show);
        }
        fn watcher_online(&self) {
            self.0.shared.tray_available.store(true, Ordering::SeqCst);
        }
        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            self.0.shared.tray_available.store(false, Ordering::SeqCst);
            // Keep the item alive so it reappears when a tray host starts.
            true
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::{MenuItem, StandardItem};
            let item = |label: &str, run: fn(&mut Self)| -> MenuItem<Self> {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(run),
                    ..Default::default()
                }
                .into()
            };
            vec![
                item("Show", |tray| tray.0.window(WindowCommand::Show)),
                MenuItem::Separator,
                item("Quicksave", |tray| tray.0.quick(QuickAction::Quicksave)),
                item("Quickload", |tray| tray.0.quick(QuickAction::Quickload)),
                MenuItem::Separator,
                item("Quit", |tray| tray.0.window(WindowCommand::Quit)),
            ]
        }
    }

    /// Starts the tray on its own D-Bus thread. Works without a tray host
    /// (the item registers when one appears); `shared.tray_available` says
    /// whether one is there.
    pub fn spawn(
        window: Sender<WindowCommand>,
        hub: Sender<HubCommand>,
        shared: Shared,
    ) -> Option<ksni::blocking::Handle<impl ksni::Tray>> {
        Tray(Targets {
            window,
            hub,
            shared,
        })
        .assume_sni_available(true)
        .spawn()
        .map_err(|error| eprintln!("tray unavailable: {error}"))
        .ok()
    }
}

#[cfg(windows)]
mod windows {
    use super::{QuickAction, Shared, Targets, WindowCommand};
    use crate::hub::HubCommand;
    use std::sync::{Arc, atomic::Ordering, mpsc::Sender};
    use tray_icon::{
        MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    /// Builds the tray icon. Call on the main thread once the event loop runs.
    pub fn build(
        window: Sender<WindowCommand>,
        hub: Sender<HubCommand>,
        shared: Shared,
    ) -> Option<TrayIcon> {
        let targets = Targets {
            window,
            hub,
            shared: shared.clone(),
        };
        let menu = Menu::new();
        let show = MenuItem::new("Show", true, None);
        let quicksave = MenuItem::new("Quicksave", true, None);
        let quickload = MenuItem::new("Quickload", true, None);
        let quit = MenuItem::new("Quit", true, None);
        menu.append_items(&[
            &show,
            &PredefinedMenuItem::separator(),
            &quicksave,
            &quickload,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;
        let ids = [
            show.id().clone(),
            quicksave.id().clone(),
            quickload.id().clone(),
            quit.id().clone(),
        ];

        let menu_targets = targets.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == ids[0] {
                menu_targets.window(WindowCommand::Show);
            } else if event.id == ids[1] {
                menu_targets.quick(QuickAction::Quicksave);
            } else if event.id == ids[2] {
                menu_targets.quick(QuickAction::Quickload);
            } else if event.id == ids[3] {
                menu_targets.window(WindowCommand::Quit);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            // Click fires on press and release; act on release (Phase 0).
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                targets.window(WindowCommand::Show);
            }
        }));

        let (rgba, width, height) = super::icon_rgba();
        let icon = tray_icon::Icon::from_rgba(rgba, width, height).ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click shows the window; right click opens the menu.
            .with_menu_on_left_click(false)
            .with_tooltip("Soft Souls Saver")
            .with_icon(icon)
            .build()
            .map_err(|error| eprintln!("tray unavailable: {error}"))
            .ok()?;
        shared.tray_available.store(true, Ordering::SeqCst);
        Some(tray)
    }
}
