//! Numpad keys for the hotkey recorder. egui reports them as the main-row
//! keys, so Ctrl and the numpad's 5 reads as `Ctrl+5`.
//!
//! On Windows the window's own messages tell them apart. Elsewhere nothing
//! does, so Settings offers to switch a recorded key with [`counterpart`].
//!
//! A numpad key needs Ctrl, Alt or Super. Alone it would be taken from every
//! other program, and with Shift it isn't a number key at all: Windows turns
//! Shift and the numpad's 7 into Home.

use eframe::egui;

/// Numpad keys and the main-row keys egui reports them as, as named in
/// hotkeys.
const COUNTERPARTS: &[(&str, &str)] = &[
    ("Numpad0", "0"),
    ("Numpad1", "1"),
    ("Numpad2", "2"),
    ("Numpad3", "3"),
    ("Numpad4", "4"),
    ("Numpad5", "5"),
    ("Numpad6", "6"),
    ("Numpad7", "7"),
    ("Numpad8", "8"),
    ("Numpad9", "9"),
    ("NumpadSubtract", "Minus"),
    ("NumpadDivide", "Slash"),
    ("NumpadDecimal", "Period"),
];

/// A press of a numpad key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    pub key: &'static str,
    /// Sent because the key is still held.
    pub repeat: bool,
}

/// Whether a numpad key can be a hotkey with these modifiers held.
pub fn allowed_with(modifiers: egui::Modifiers) -> bool {
    modifiers.ctrl || modifiers.alt || modifiers.mac_cmd
}

/// `Ctrl+Numpad5` for `Ctrl+5`, and the other way round. `None` when the key
/// is only in one of the two places, or can't be a hotkey on the numpad.
pub fn counterpart(hotkey: &str) -> Option<String> {
    let (modifiers, key) = hotkey.rsplit_once('+')?;
    let other = COUNTERPARTS.iter().find_map(|&(numpad, main)| {
        if key == main {
            Some(numpad)
        } else {
            (key == numpad).then_some(main)
        }
    })?;
    (modifiers != "Shift").then(|| format!("{modifiers}+{other}"))
}

#[cfg(windows)]
pub use windows::{take, watch};

/// The numpad key pressed since the last call: never known here.
#[cfg(not(windows))]
pub fn take() -> Option<Press> {
    None
}

#[cfg(windows)]
mod windows {
    use super::{COUNTERPARTS, Press};
    use std::cell::Cell;
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_SYSKEYDOWN},
    };
    use winit::platform::windows::EventLoopBuilderExtWindows as _;

    thread_local! {
        /// The numpad key pressed last. The messages and the window's frames
        /// are handled on the same thread.
        static PRESSED: Cell<Option<Press>> = const { Cell::new(None) };
    }

    /// Notes each numpad key the app's windows get.
    pub fn watch(builder: &mut winit::event_loop::EventLoopBuilder<eframe::UserEvent>) {
        builder.with_msg_hook(|message| {
            // SAFETY: winit passes a pointer to the MSG it is about to
            // dispatch.
            let message = unsafe { &*message.cast::<MSG>() };
            see(message.message, message.wParam as u16, message.lParam);
            false // winit handles it as usual
        });
    }

    pub fn see(message: u32, vk: u16, lparam: isize) {
        if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
            && let Some(key) = name(vk)
        {
            PRESSED.set(Some(Press {
                key,
                // Bit 30: the key was already down.
                repeat: lparam & (1 << 30) != 0,
            }));
        }
    }

    /// The numpad key pressed since the last call.
    pub fn take() -> Option<Press> {
        PRESSED.take()
    }

    fn name(vk: u16) -> Option<&'static str> {
        Some(match vk {
            VK_NUMPAD0..=VK_NUMPAD9 => COUNTERPARTS[usize::from(vk - VK_NUMPAD0)].0,
            VK_ADD => "NumpadAdd",
            VK_SUBTRACT => "NumpadSubtract",
            VK_MULTIPLY => "NumpadMultiply",
            VK_DIVIDE => "NumpadDivide",
            VK_DECIMAL => "NumpadDecimal",
            _ => return None,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use global_hotkey::hotkey::HotKey;

        /// Sends real messages through winit's event loop, as eframe runs it.
        #[test]
        fn watch_sees_the_numpad_keys_of_an_event_loop() {
            use windows_sys::Win32::{
                System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::PostThreadMessageW,
            };
            use winit::{
                application::ApplicationHandler,
                event::WindowEvent,
                event_loop::{ActiveEventLoop, EventLoop},
                platform::pump_events::EventLoopExtPumpEvents as _,
                window::WindowId,
            };
            struct Idle;
            impl ApplicationHandler<eframe::UserEvent> for Idle {
                fn resumed(&mut self, _: &ActiveEventLoop) {}
                fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
            }
            let mut builder = EventLoop::<eframe::UserEvent>::with_user_event();
            builder.with_any_thread(true);
            watch(&mut builder);
            let mut event_loop = builder.build().unwrap();
            let mut press = |vk: u16| {
                // SAFETY: posts a message to this thread's own queue.
                let posted = unsafe {
                    PostThreadMessageW(GetCurrentThreadId(), WM_KEYDOWN, usize::from(vk), 0)
                };
                assert_ne!(posted, 0);
                event_loop.pump_app_events(Some(std::time::Duration::ZERO), &mut Idle);
                take().map(|press| press.key)
            };
            assert_eq!(press(VK_NUMPAD5), Some("Numpad5"));
            assert_eq!(press(VK_5), None);
        }

        #[test]
        fn names_every_numpad_key_as_a_hotkey() {
            assert_eq!(name(VK_NUMPAD0), Some("Numpad0"));
            assert_eq!(name(VK_NUMPAD9), Some("Numpad9"));
            // The main row's 5, and what the numpad's 7 is without Num Lock.
            assert_eq!(name(VK_5), None);
            assert_eq!(name(VK_HOME), None);
            for vk in VK_NUMPAD0..=VK_DIVIDE {
                if let Some(name) = name(vk) {
                    assert!(name.parse::<HotKey>().is_ok(), "{name}");
                }
            }
        }
    }
}

#[cfg(all(test, windows))]
pub use windows::see;

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::HotKey;

    #[test]
    fn counterpart_switches_between_the_numpad_and_the_main_row() {
        for &(numpad, main) in COUNTERPARTS {
            let (numpad, main) = (format!("Ctrl+{numpad}"), format!("Ctrl+{main}"));
            assert_eq!(counterpart(&main).as_ref(), Some(&numpad));
            assert_eq!(counterpart(&numpad).as_ref(), Some(&main));
            let parsed = [&numpad, &main].map(|key| key.parse::<HotKey>().unwrap());
            assert_ne!(parsed[0], parsed[1]);
        }
        assert_eq!(
            counterpart("Ctrl+Alt+5").as_deref(),
            Some("Ctrl+Alt+Numpad5")
        );
        for key in ["5", "Shift+5", "Ctrl+F5", "Ctrl+NumpadAdd", ""] {
            assert_eq!(counterpart(key), None, "{key}");
        }
    }
}
