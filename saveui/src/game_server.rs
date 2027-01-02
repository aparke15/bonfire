//! The hotkeys on a game's own X server (Linux).
//!
//! `global-hotkey` takes keys on `$DISPLAY` and nowhere else. That is the
//! game's X server too on an ordinary desktop, but not under gamescope: the
//! Steam Deck's Game Mode gives games a server of their own, and a key goes
//! only to the server of the window in focus.
//! [`servers`] finds the ones `global-hotkey` misses, and a [`Listener`]
//! holds the keys on one of them.

use crate::hub::QuickAction;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    errors::ReplyError,
    protocol::{
        ErrorKind, Event,
        xkb::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, GrabMode, KeyButMask, Keycode, Keysym, ModMask, Window},
    },
    rust_connection::RustConnection,
};

/// How often a listener looks for key presses, as `global-hotkey` does.
const POLL: Duration = Duration::from_millis(50);
/// How long until a key another program holds, or a server that has gone, is
/// tried again.
const RETRY: Duration = Duration::from_secs(1);
/// How long letting go may take. Only a server that hangs takes longer.
const LET_GO: Duration = Duration::from_secs(1);

// ---- which servers ----

/// The X servers the running `games` draw on, except `$DISPLAY`, by number:
/// 1 for `:1`.
pub fn servers(games: &BTreeSet<u32>) -> BTreeSet<u32> {
    let own = std::env::var("DISPLAY")
        .ok()
        .and_then(|display| server_number(&display));
    let (proc, sockets) = (Path::new("/proc"), Path::new("/tmp/.X11-unix"));
    games
        .iter()
        .filter_map(|&pid| server_of(pid, proc, sockets))
        .filter(|&server| Some(server) != own)
        .collect()
}

/// The server a game draws on. Its own environment says so, unless Proton's
/// container gave the server another name inside; then there is no socket of
/// that name out here, and Steam's `reaper`, which runs outside the
/// container, has the right one.
fn server_of(game: u32, proc: &Path, sockets: &Path) -> Option<u32> {
    let server = |pid: u32| {
        let environ = fs::read(proc.join(pid.to_string()).join("environ")).ok()?;
        let server = server_number(&env_value(&environ, "DISPLAY")?)?;
        let exists = sockets.join(format!("X{server}")).exists();
        exists.then_some(server)
    };
    server(game).or_else(|| server(reaper_of(game, proc)?))
}

/// The `reaper SteamLaunch …` process Steam started `game` under.
fn reaper_of(game: u32, proc: &Path) -> Option<u32> {
    let mut pid = game;
    // A chain of parents is far shorter than this; it only ends a loop made
    // of process IDs reused while reading.
    for _ in 0..64 {
        // Not always valid text: the kernel cuts the name in it at 15 bytes.
        let status = fs::read(proc.join(pid.to_string()).join("status")).ok()?;
        pid = String::from_utf8_lossy(&status)
            .lines()
            .find_map(|line| line.strip_prefix("PPid:"))?
            .trim()
            .parse()
            .ok()?;
        let cmdline = fs::read(proc.join(pid.to_string()).join("cmdline")).ok()?;
        let mut args = cmdline.split(|byte| *byte == 0);
        if args.next().is_some_and(|arg| arg.ends_with(b"reaper"))
            && args.next() == Some(b"SteamLaunch")
        {
            return Some(pid);
        }
    }
    None
}

/// The number of a local server: 1 for `:1` and `:1.0`. `None` for another
/// machine's, such as `localhost:10.0` over SSH.
fn server_number(display: &str) -> Option<u32> {
    let (host, number) = display.rsplit_once(':')?;
    if !matches!(host, "" | "unix") {
        return None;
    }
    number.split('.').next()?.parse().ok()
}

/// A variable in `/proc/<pid>/environ`.
fn env_value(environ: &[u8], name: &str) -> Option<String> {
    environ.split(|byte| *byte == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        Some(String::from_utf8_lossy(value).into_owned())
    })
}

// ---- holding the keys ----

/// For each server, the actions whose key isn't held there, and why.
pub type Problems = Arc<Mutex<BTreeMap<u32, Vec<(QuickAction, String)>>>>;

/// Holds keys on one X server, on a thread of its own, until dropped. A key
/// another program has is tried again, and so is the server if it goes away.
pub struct Listener {
    /// Dropped to stop the thread.
    stop: Option<Sender<Infallible>>,
    /// Disconnects when the thread has let go.
    stopped: Receiver<Infallible>,
}

impl Listener {
    /// `pressed` is called on the listener's thread.
    pub fn start(
        server: u32,
        keys: &[(QuickAction, HotKey)],
        problems: Problems,
        pressed: impl Fn(QuickAction) + Send + 'static,
    ) -> Self {
        let keys = keys.to_vec();
        let (stop, stopping) = mpsc::channel();
        let (stopped_sender, stopped) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(format!("hotkeys :{server}"))
            .spawn(move || {
                let _stopped = stopped_sender;
                let report = |found: Vec<(QuickAction, String)>| {
                    problems.lock().unwrap().insert(server, found);
                };
                while let Err(error) = hold(server, &keys, &stopping, &report, &pressed) {
                    let error = error.to_string();
                    report(keys.iter().map(|(a, _)| (*a, error.clone())).collect());
                    if told_to_stop(&stopping, RETRY) {
                        break;
                    }
                }
            });
        if let Err(error) = thread {
            eprintln!("can't start the hotkeys thread for X server :{server}: {error}");
        }
        Self {
            stop: Some(stop),
            stopped,
        }
    }
}

impl Drop for Listener {
    /// Returns once the keys are let go.
    fn drop(&mut self) {
        self.stop = None;
        let _ = self.stopped.recv_timeout(LET_GO);
    }
}

/// Waits up to `timeout` for the listener to be dropped.
fn told_to_stop(stopping: &Receiver<Infallible>, timeout: Duration) -> bool {
    stopping.recv_timeout(timeout) != Err(RecvTimeoutError::Timeout)
}

/// Holds the keys on `server` until told to stop. Fails when the server
/// can't be reached or goes away.
fn hold(
    server: u32,
    keys: &[(QuickAction, HotKey)],
    stopping: &Receiver<Infallible>,
    report: &impl Fn(Vec<(QuickAction, String)>),
    pressed: &impl Fn(QuickAction),
) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = RustConnection::connect(Some(&format!(":{server}")))?;
    report_held_keys_once(&connection)?;
    let root = connection.setup().roots[screen].root;
    // The keycode each key is held with, while it is.
    let mut held: Vec<Option<Keycode>> = vec![None; keys.len()];
    let mut next_try = Instant::now();
    // The key that is down, whose further presses are only repeats.
    let mut down = None;
    loop {
        while let Some(event) = connection.poll_for_event()? {
            match event {
                Event::KeyPress(press) => {
                    let repeat = down.replace(press.detail) == Some(press.detail);
                    let hit = keys.iter().zip(&held).find(|((_, hotkey), code)| {
                        **code == Some(press.detail)
                            && modifiers(hotkey.mods) == without_locks(press.state)
                    });
                    if let Some(((action, _), _)) = hit
                        && !repeat
                    {
                        pressed(*action);
                    }
                }
                Event::KeyRelease(release) if down == Some(release.detail) => down = None,
                // Another keyboard or layout: the keys may have moved.
                Event::MappingNotify(_) => {
                    let_go(&connection, root)?;
                    held.fill(None);
                    next_try = Instant::now();
                }
                _ => {}
            }
        }
        if held.contains(&None) && Instant::now() >= next_try {
            let mut problems = Vec::new();
            for ((action, hotkey), code) in keys.iter().zip(&mut held) {
                if code.is_none() {
                    match take(&connection, root, *hotkey)? {
                        Ok(taken) => *code = Some(taken),
                        Err(why) => problems.push((*action, why)),
                    }
                }
            }
            report(problems);
            next_try = Instant::now() + RETRY;
        }
        if told_to_stop(stopping, POLL) {
            let_go(&connection, root)?;
            return Ok(());
        }
    }
}

/// Without this a key held down looks like one pressed again and again.
fn report_held_keys_once(connection: &RustConnection) -> Result<(), ReplyError> {
    // Asked first: on a server without the extension the request itself
    // fails, and the hotkeys still work.
    if connection
        .extension_information(xkb::X11_EXTENSION_NAME)?
        .is_none()
    {
        return Ok(());
    }
    connection.xkb_use_extension(1, 0)?.reply()?;
    let none = Default::default();
    connection
        .xkb_per_client_flags(
            xkb::ID::USE_CORE_KBD.into(),
            xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
            xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
            none,
            none,
            none,
        )?
        .reply()?;
    Ok(())
}

/// Takes one key and returns its keycode, or why it can't be taken now. Fails
/// when the server is gone.
fn take(
    connection: &RustConnection,
    root: Window,
    hotkey: HotKey,
) -> Result<Result<Keycode, String>, ReplyError> {
    let Some(keysym) = keysym(hotkey.key) else {
        return Ok(Err("this key can't be a hotkey here".into()));
    };
    let Some(code) = keycode(connection, keysym)? else {
        return Ok(Err("the keyboard layout doesn't have this key".into()));
    };
    let mods = modifiers(hotkey.mods);
    for locks in lock_combinations() {
        let grab = connection.grab_key(
            false,
            root,
            mods | locks,
            code,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )?;
        match grab.check() {
            Ok(()) => {}
            Err(ReplyError::X11Error(error)) => {
                // All or nothing: a key that works until Caps Lock is on
                // would be worse than one that says it doesn't.
                for locks in lock_combinations() {
                    connection
                        .ungrab_key(code, root, mods | locks)?
                        .ignore_error();
                }
                return Ok(Err(match error.error_kind {
                    ErrorKind::Access => "another program has this key".into(),
                    kind => format!("the X server refused ({kind:?})"),
                }));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Ok(code))
}

/// Lets go of every key this connection holds, and waits until it's done.
fn let_go(connection: &RustConnection, root: Window) -> Result<(), ReplyError> {
    const ANY_KEY: Keycode = 0;
    connection.ungrab_key(ANY_KEY, root, ModMask::ANY)?.check()
}

fn keycode(connection: &RustConnection, keysym: Keysym) -> Result<Option<Keycode>, ReplyError> {
    let setup = connection.setup();
    let (first, last) = (setup.min_keycode, setup.max_keycode);
    let mapping = connection
        .get_keyboard_mapping(first, last - first + 1)?
        .reply()?;
    let per_code = usize::from(mapping.keysyms_per_keycode).max(1);
    let index = mapping
        .keysyms
        .chunks(per_code)
        .position(|keysyms| keysyms.contains(&keysym));
    Ok(index.map(|index| first + index as Keycode))
}

// ---- keys ----

/// X11 counts Num Lock and Caps Lock as modifiers while they're on, and a
/// grab is for one exact combination: with neither, either, and both.
/// `ModMask::ANY` would cover them in one, but is refused if any single
/// combination of the key is taken.
fn lock_combinations() -> [ModMask; 4] {
    let (num_lock, caps_lock) = (ModMask::M2, ModMask::LOCK);
    [
        ModMask::default(),
        num_lock,
        caps_lock,
        num_lock | caps_lock,
    ]
}

fn modifiers(mods: Modifiers) -> ModMask {
    [
        (Modifiers::SHIFT, ModMask::SHIFT),
        (Modifiers::CONTROL, ModMask::CONTROL),
        (Modifiers::ALT, ModMask::M1),
        (Modifiers::META, ModMask::M4),
    ]
    .into_iter()
    .filter(|(modifier, _)| mods.contains(*modifier))
    .fold(ModMask::default(), |all, (_, mask)| all | mask)
}

/// The modifiers held during a press, as [`modifiers`] has them.
fn without_locks(state: KeyButMask) -> ModMask {
    let counted = KeyButMask::SHIFT | KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::MOD4;
    ModMask::from((state & counted).bits())
}

/// The X11 name of a key, as `global-hotkey` has it on `$DISPLAY`. `None` for
/// keys no keyboard layout has.
fn keysym(key: Code) -> Option<Keysym> {
    use xkeysym::key as x;
    Some(match key {
        Code::KeyA => x::A,
        Code::KeyB => x::B,
        Code::KeyC => x::C,
        Code::KeyD => x::D,
        Code::KeyE => x::E,
        Code::KeyF => x::F,
        Code::KeyG => x::G,
        Code::KeyH => x::H,
        Code::KeyI => x::I,
        Code::KeyJ => x::J,
        Code::KeyK => x::K,
        Code::KeyL => x::L,
        Code::KeyM => x::M,
        Code::KeyN => x::N,
        Code::KeyO => x::O,
        Code::KeyP => x::P,
        Code::KeyQ => x::Q,
        Code::KeyR => x::R,
        Code::KeyS => x::S,
        Code::KeyT => x::T,
        Code::KeyU => x::U,
        Code::KeyV => x::V,
        Code::KeyW => x::W,
        Code::KeyX => x::X,
        Code::KeyY => x::Y,
        Code::KeyZ => x::Z,
        Code::Digit0 => x::_0,
        Code::Digit1 => x::_1,
        Code::Digit2 => x::_2,
        Code::Digit3 => x::_3,
        Code::Digit4 => x::_4,
        Code::Digit5 => x::_5,
        Code::Digit6 => x::_6,
        Code::Digit7 => x::_7,
        Code::Digit8 => x::_8,
        Code::Digit9 => x::_9,
        Code::Backquote => x::quoteleft,
        Code::Backslash | Code::IntlBackslash => x::backslash,
        Code::BracketLeft => x::bracketleft,
        Code::BracketRight => x::bracketright,
        Code::Comma => x::comma,
        Code::Equal => x::equal,
        Code::Minus => x::minus,
        Code::Period => x::period,
        Code::Quote => x::apostrophe,
        Code::Semicolon => x::semicolon,
        Code::Slash => x::slash,
        Code::IntlRo => x::kana_RO,
        Code::IntlYen => x::yen,
        Code::Backspace => x::BackSpace,
        Code::CapsLock => x::Caps_Lock,
        Code::ContextMenu => x::Menu,
        Code::Enter => x::Return,
        Code::Space => x::space,
        Code::Tab => x::Tab,
        Code::Escape => x::Escape,
        Code::Delete => x::Delete,
        Code::End => x::End,
        Code::Help => x::Help,
        Code::Home => x::Home,
        Code::Insert => x::Insert,
        Code::PageDown => x::Page_Down,
        Code::PageUp => x::Page_Up,
        Code::ArrowDown => x::Down,
        Code::ArrowLeft => x::Left,
        Code::ArrowRight => x::Right,
        Code::ArrowUp => x::Up,
        Code::Pause => x::Pause,
        Code::PrintScreen => x::Print,
        Code::ScrollLock => x::Scroll_Lock,
        Code::NumLock => x::Num_Lock,
        Code::Numpad0 => x::KP_0,
        Code::Numpad1 => x::KP_1,
        Code::Numpad2 => x::KP_2,
        Code::Numpad3 => x::KP_3,
        Code::Numpad4 => x::KP_4,
        Code::Numpad5 => x::KP_5,
        Code::Numpad6 => x::KP_6,
        Code::Numpad7 => x::KP_7,
        Code::Numpad8 => x::KP_8,
        Code::Numpad9 => x::KP_9,
        Code::NumpadAdd => x::KP_Add,
        Code::NumpadClear => x::KP_Begin,
        Code::NumpadComma => x::KP_Separator,
        Code::NumpadDecimal => x::KP_Decimal,
        Code::NumpadDivide => x::KP_Divide,
        Code::NumpadEnter => x::KP_Enter,
        Code::NumpadEqual => x::KP_Equal,
        Code::NumpadMultiply => x::KP_Multiply,
        Code::NumpadSubtract => x::KP_Subtract,
        Code::F1 => x::F1,
        Code::F2 => x::F2,
        Code::F3 => x::F3,
        Code::F4 => x::F4,
        Code::F5 => x::F5,
        Code::F6 => x::F6,
        Code::F7 => x::F7,
        Code::F8 => x::F8,
        Code::F9 => x::F9,
        Code::F10 => x::F10,
        Code::F11 => x::F11,
        Code::F12 => x::F12,
        Code::F13 => x::F13,
        Code::F14 => x::F14,
        Code::F15 => x::F15,
        Code::F16 => x::F16,
        Code::F17 => x::F17,
        Code::F18 => x::F18,
        Code::F19 => x::F19,
        Code::F20 => x::F20,
        Code::F21 => x::F21,
        Code::F22 => x::F22,
        Code::F23 => x::F23,
        Code::F24 => x::F24,
        Code::AudioVolumeDown => x::XF86_AudioLowerVolume,
        Code::AudioVolumeMute => x::XF86_AudioMute,
        Code::AudioVolumeUp => x::XF86_AudioRaiseVolume,
        Code::MediaPlay => x::XF86_AudioPlay,
        Code::MediaPause => x::XF86_AudioPause,
        Code::MediaStop => x::XF86_AudioStop,
        Code::MediaTrackNext => x::XF86_AudioNext,
        Code::MediaTrackPrevious => x::XF86_AudioPrev,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A made-up `/proc` and `/tmp/.X11-unix`.
    struct Host(tempfile::TempDir);

    impl Host {
        fn new(servers: &[u32]) -> Self {
            let host = Self(tempfile::tempdir().unwrap());
            fs::create_dir(host.sockets()).unwrap();
            for server in servers {
                fs::write(host.sockets().join(format!("X{server}")), "").unwrap();
            }
            host
        }
        fn proc(&self) -> PathBuf {
            self.0.path().join("proc")
        }
        fn sockets(&self) -> PathBuf {
            self.0.path().join("sockets")
        }
        fn process(&self, pid: u32, parent: u32, cmdline: &str, environ: &str) {
            let dir = self.proc().join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            // A name cut in the middle of a character, as the kernel does.
            let mut status = b"Name:\tDarkSoulsIII\xe3\n".to_vec();
            status.extend(format!("PPid:\t{parent}\n").bytes());
            fs::write(dir.join("status"), status).unwrap();
            fs::write(dir.join("cmdline"), cmdline).unwrap();
            fs::write(dir.join("environ"), environ).unwrap();
        }
        /// A game Steam started, with one process in between.
        fn game(&self, its_display: &str, reapers_display: &str) -> Option<u32> {
            self.process(1, 0, "/sbin/init\0", "");
            self.process(
                10,
                1,
                "/home/deck/.local/share/Steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=374320\0",
                reapers_display,
            );
            self.process(20, 10, "pv-adverb\0", "");
            self.process(30, 20, "S:\\Game\\DarkSoulsIII.exe\0", its_display);
            server_of(30, &self.proc(), &self.sockets())
        }
    }

    #[test]
    fn a_game_is_on_the_server_its_environment_names() {
        let host = Host::new(&[0, 1, 2]);
        let environ = "OLD_DISPLAY=:7\0DISPLAY=:1\0HOME=/home/deck\0";
        assert_eq!(host.game(environ, "DISPLAY=:1\0"), Some(1));
        // `gamescope -- %command%` on a desktop: Steam is on the desktop's.
        assert_eq!(host.game("DISPLAY=:2\0", "DISPLAY=:0\0"), Some(2));
    }

    #[test]
    fn steams_reaper_answers_for_a_game_whose_container_renames_the_server() {
        let host = Host::new(&[0, 1]);
        assert_eq!(host.game("DISPLAY=:99\0", "DISPLAY=:1.0\0"), Some(1));
        assert_eq!(host.game("", "DISPLAY=:1\0"), Some(1));
        assert_eq!(host.game("", ""), None);
    }

    #[test]
    fn a_game_started_without_steam_or_already_gone_is_no_trouble() {
        let host = Host::new(&[0]);
        host.process(1, 0, "/sbin/init\0", "");
        host.process(30, 1, "DarkSoulsIII.exe\0", "DISPLAY=:5\0");
        assert_eq!(server_of(30, &host.proc(), &host.sockets()), None);
        assert_eq!(server_of(31, &host.proc(), &host.sockets()), None);
    }

    #[test]
    fn reads_display_names() {
        assert_eq!(server_number(":1"), Some(1));
        assert_eq!(server_number(":12.0"), Some(12));
        assert_eq!(server_number("unix:0"), Some(0));
        assert_eq!(server_number("localhost:10.0"), None);
        assert_eq!(server_number("wayland-0"), None);
        assert_eq!(server_number(""), None);
    }

    #[test]
    fn keys_translate_to_x11() {
        let key = |text: &str| {
            let hotkey = text.parse::<HotKey>().unwrap();
            (keysym(hotkey.key), modifiers(hotkey.mods))
        };
        assert_eq!(key("F5"), (Some(0xffc2), ModMask::default()));
        assert_eq!(key("F9"), (Some(0xffc6), ModMask::default()));
        assert_eq!(
            key("Ctrl+Alt+Shift+Super+KeyQ"),
            (
                Some(0x51),
                ModMask::CONTROL | ModMask::M1 | ModMask::SHIFT | ModMask::M4
            )
        );
        // Num Lock and Caps Lock don't count, and a mouse button isn't one.
        let state = KeyButMask::CONTROL | KeyButMask::MOD2 | KeyButMask::LOCK | KeyButMask::BUTTON1;
        assert_eq!(without_locks(state), ModMask::CONTROL);
    }

    /// A real X server with no screen, to press keys on.
    struct Xvfb {
        process: std::process::Child,
        number: u32,
    }

    impl Xvfb {
        /// `None` where Xvfb isn't installed.
        fn start(number: u32) -> Option<Self> {
            let process = std::process::Command::new("Xvfb")
                .arg(format!(":{number}"))
                .args(["-nolisten", "tcp"])
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()?;
            Some(Self { process, number })
        }

        fn connect(&self) -> Keyboard {
            let connection = wait_for("the X server", || {
                RustConnection::connect(Some(&format!(":{}", self.number))).ok()
            });
            let root = connection.0.setup().roots[connection.1].root;
            Keyboard(connection.0, root)
        }
    }

    impl Drop for Xvfb {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    /// Another program on the server, which also presses the keys.
    struct Keyboard(RustConnection, Window);

    impl Keyboard {
        fn code(&self, keysym: Keysym) -> Keycode {
            keycode(&self.0, keysym).unwrap().unwrap()
        }
        fn set(&self, keysym: Keysym, down: bool) {
            use x11rb::protocol::{xproto, xtest::ConnectionExt as _};
            let event = if down {
                xproto::KEY_PRESS_EVENT
            } else {
                xproto::KEY_RELEASE_EVENT
            };
            let code = self.code(keysym);
            let sent = self
                .0
                .xtest_fake_input(event, code, x11rb::CURRENT_TIME, self.1, 0, 0, 0);
            sent.unwrap().check().unwrap();
        }
        fn tap(&self, keysym: Keysym) {
            self.set(keysym, true);
            self.set(keysym, false);
        }
        fn take(&self, hotkey: &str) -> Result<Keycode, String> {
            take(&self.0, self.1, hotkey.parse().unwrap()).unwrap()
        }
    }

    fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < deadline, "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_listener_hears_its_keys_on_a_real_server() {
        use xkeysym::key::{Control_L, F5, F9, Num_Lock};
        // Above what desktops and CI use.
        let number = 7_340;
        let Some(server) = Xvfb::start(number) else {
            assert!(std::env::var_os("CI").is_none(), "CI needs Xvfb");
            eprintln!("skipped: Xvfb isn't installed");
            return;
        };
        let keyboard = server.connect();
        // Another program has Ctrl+F9 with Num Lock only, which is enough.
        let f9 = keyboard.code(F9);
        let grab = |keyboard: &Keyboard| {
            let mods = ModMask::CONTROL | ModMask::M2;
            let (connection, root) = (&keyboard.0, keyboard.1);
            let mode = GrabMode::ASYNC;
            let grab = connection.grab_key(false, root, mods, f9, mode, mode);
            grab.unwrap().check().unwrap();
        };
        grab(&keyboard);

        let problems = Problems::default();
        let (sender, pressed) = mpsc::channel();
        let keys = [
            (QuickAction::Quicksave, "F5".parse().unwrap()),
            (QuickAction::Quickload, "Ctrl+F9".parse().unwrap()),
        ];
        let listener = Listener::start(number, &keys, problems.clone(), move |action| {
            let _ = sender.send(action);
        });
        let failed = |count: usize| {
            wait_for("the keys to be tried", || {
                let problems = problems.lock().unwrap();
                let problems = problems.get(&number)?;
                (problems.len() == count).then(|| problems.clone())
            })
        };
        let next = || pressed.recv_timeout(Duration::from_secs(5)).unwrap();
        let quiet = || assert!(pressed.recv_timeout(POLL * 4).is_err());

        // F5 works, and the taken key is the only one that doesn't.
        assert_eq!(failed(1)[0].0, QuickAction::Quickload);
        keyboard.tap(F5);
        assert_eq!(next(), QuickAction::Quicksave);
        // Held down past the server's repeat delay (660 ms) it acts once.
        keyboard.set(F5, true);
        assert_eq!(next(), QuickAction::Quicksave);
        std::thread::sleep(Duration::from_millis(1200));
        keyboard.set(F5, false);
        quiet();

        // Once the other program lets go, the key is taken, whole.
        let_go(&keyboard.0, keyboard.1).unwrap();
        failed(0);
        keyboard.tap(Num_Lock);
        keyboard.tap(F9);
        quiet();
        keyboard.set(Control_L, true);
        keyboard.tap(F9);
        keyboard.set(Control_L, false);
        assert_eq!(next(), QuickAction::Quickload);

        // The server goes and another one takes its place.
        drop(keyboard);
        drop(server);
        failed(2);
        let server = Xvfb::start(number).unwrap();
        let keyboard = server.connect();
        failed(0);
        keyboard.tap(F5);
        assert_eq!(next(), QuickAction::Quicksave);

        // Nobody else gets the keys until the listener is dropped, and then
        // at once.
        assert!(keyboard.take("F5").is_err());
        drop(listener);
        keyboard.take("F5").unwrap();
        keyboard.take("Ctrl+F9").unwrap();
    }
}
