//! Windows low-level keyboard hook, a second source for the hotkeys.
//!
//! Some games (Dark Souls III and Sekiro in beta testing) register raw input
//! with `RIDEV_NOHOTKEYS`, which stops `RegisterHotKey` hotkeys from firing
//! while the game has focus. A `WH_KEYBOARD_LL` hook sees every key press
//! before that, so the keys work in those games too. The hook never swallows
//! keys; when both sources fire, the hub drops the duplicate.
//!
//! The hook procedure has no user data, so the bindings live in a static.
//! It runs on its own thread with a message loop, and must return quickly:
//! it only sends a command to the hub.

use crate::hub::{HubCommand, QuickAction};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::{
    collections::HashSet,
    sync::{Mutex, Once, mpsc::Sender},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
            SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
            WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    vk: u16,
    mods: Mods,
    action: QuickAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Mods {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
}

struct State {
    hub: Sender<HubCommand>,
    bindings: Vec<Binding>,
    /// Keys currently held, so auto-repeat doesn't fire again.
    held: HashSet<u32>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static START: Once = Once::new();

/// Replaces the bound keys, starting the hook on first use. Returns the keys
/// the hook can't watch (it covers the common keys; those still work through
/// `RegisterHotKey`).
pub fn set_bindings(hub: Sender<HubCommand>, hotkeys: &[(HotKey, QuickAction)]) -> Vec<String> {
    let mut unsupported = Vec::new();
    let bindings = hotkeys
        .iter()
        .filter_map(|(hotkey, action)| match vk(hotkey.key) {
            Some(vk) => Some(Binding {
                vk,
                mods: Mods {
                    ctrl: hotkey.mods.contains(Modifiers::CONTROL),
                    alt: hotkey.mods.contains(Modifiers::ALT),
                    shift: hotkey.mods.contains(Modifiers::SHIFT),
                    win: hotkey.mods.contains(Modifiers::META),
                },
                action: *action,
            }),
            None => {
                unsupported.push(format!("{:?}", hotkey.key));
                None
            }
        })
        .collect::<Vec<_>>();
    let empty = bindings.is_empty();
    *STATE.lock().unwrap() = Some(State {
        hub,
        bindings,
        held: HashSet::new(),
    });
    if !empty {
        START.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("keyhook".into())
                .spawn(run);
        });
    }
    unsupported
}

fn run() {
    // SAFETY: standard hook installation; the procedure is a plain
    // `extern "system"` function that lives for the whole program.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(procedure), module, 0);
        if hook.is_null() {
            eprintln!("keyboard hook unavailable");
            return;
        }
        // Low-level hooks are called through this thread's message loop.
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn procedure(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, lparam points at a
        // KBDLLHOOKSTRUCT.
        let vk = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode };
        let message = wparam as u32;
        if message == WM_KEYDOWN || message == WM_SYSKEYDOWN {
            key_down(vk);
        } else if (message == WM_KEYUP || message == WM_SYSKEYUP)
            && let Ok(mut state) = STATE.lock()
            && let Some(state) = state.as_mut()
        {
            state.held.remove(&vk);
        }
    }
    // SAFETY: passes the event on unchanged; the hook handle is ignored.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

fn key_down(vk: u32) {
    let Ok(mut state) = STATE.lock() else { return };
    let Some(state) = state.as_mut() else { return };
    if !state.held.insert(vk) {
        return; // auto-repeat
    }
    if !state
        .bindings
        .iter()
        .any(|binding| u32::from(binding.vk) == vk)
    {
        return;
    }
    let mods = current_mods();
    if let Some(binding) = state
        .bindings
        .iter()
        .find(|binding| u32::from(binding.vk) == vk && binding.mods == mods)
    {
        let _ = state.hub.send(HubCommand::quick(binding.action));
    }
}

fn current_mods() -> Mods {
    // SAFETY: GetAsyncKeyState only reads key state.
    let down = |vk: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    Mods {
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        shift: down(VK_SHIFT),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

/// The virtual-key code for the keys people use as hotkeys.
fn vk(code: Code) -> Option<u16> {
    let letters = [
        Code::KeyA,
        Code::KeyB,
        Code::KeyC,
        Code::KeyD,
        Code::KeyE,
        Code::KeyF,
        Code::KeyG,
        Code::KeyH,
        Code::KeyI,
        Code::KeyJ,
        Code::KeyK,
        Code::KeyL,
        Code::KeyM,
        Code::KeyN,
        Code::KeyO,
        Code::KeyP,
        Code::KeyQ,
        Code::KeyR,
        Code::KeyS,
        Code::KeyT,
        Code::KeyU,
        Code::KeyV,
        Code::KeyW,
        Code::KeyX,
        Code::KeyY,
        Code::KeyZ,
    ];
    let digits = [
        Code::Digit0,
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];
    let numpad = [
        Code::Numpad0,
        Code::Numpad1,
        Code::Numpad2,
        Code::Numpad3,
        Code::Numpad4,
        Code::Numpad5,
        Code::Numpad6,
        Code::Numpad7,
        Code::Numpad8,
        Code::Numpad9,
    ];
    let functions = [
        Code::F1,
        Code::F2,
        Code::F3,
        Code::F4,
        Code::F5,
        Code::F6,
        Code::F7,
        Code::F8,
        Code::F9,
        Code::F10,
        Code::F11,
        Code::F12,
        Code::F13,
        Code::F14,
        Code::F15,
        Code::F16,
        Code::F17,
        Code::F18,
        Code::F19,
        Code::F20,
        Code::F21,
        Code::F22,
        Code::F23,
        Code::F24,
    ];
    let index = |keys: &[Code]| keys.iter().position(|key| *key == code).map(|i| i as u16);
    if let Some(i) = index(&letters) {
        return Some(VK_A + i);
    }
    if let Some(i) = index(&digits) {
        return Some(VK_0 + i);
    }
    if let Some(i) = index(&numpad) {
        return Some(VK_NUMPAD0 + i);
    }
    if let Some(i) = index(&functions) {
        return Some(VK_F1 + i);
    }
    Some(match code {
        Code::Space => VK_SPACE,
        Code::Tab => VK_TAB,
        Code::Backquote => VK_OEM_3,
        Code::Minus => VK_OEM_MINUS,
        Code::Equal => VK_OEM_PLUS,
        Code::BracketLeft => VK_OEM_4,
        Code::BracketRight => VK_OEM_6,
        Code::Backslash => VK_OEM_5,
        Code::Semicolon => VK_OEM_1,
        Code::Quote => VK_OEM_7,
        Code::Comma => VK_OEM_COMMA,
        Code::Period => VK_OEM_PERIOD,
        Code::Slash => VK_OEM_2,
        Code::Insert => VK_INSERT,
        Code::Delete => VK_DELETE,
        Code::Home => VK_HOME,
        Code::End => VK_END,
        Code::PageUp => VK_PRIOR,
        Code::PageDown => VK_NEXT,
        Code::ArrowUp => VK_UP,
        Code::ArrowDown => VK_DOWN,
        Code::ArrowLeft => VK_LEFT,
        Code::ArrowRight => VK_RIGHT,
        Code::Pause => VK_PAUSE,
        Code::ScrollLock => VK_SCROLL,
        Code::PrintScreen => VK_SNAPSHOT,
        Code::NumpadAdd => VK_ADD,
        Code::NumpadSubtract => VK_SUBTRACT,
        Code::NumpadMultiply => VK_MULTIPLY,
        Code::NumpadDivide => VK_DIVIDE,
        Code::NumpadDecimal => VK_DECIMAL,
        _ => return None,
    })
}
