//! Steam Deck: what can Bonfire see and hear in Game Mode?
//!
//!   deck-probe            report once: session, games, saves, X servers, pads
//!   deck-probe watch      log F5/F9 and the back buttons until stopped
//!   deck-probe install    run `watch` in the background in every session
//!   deck-probe uninstall  undo `install`
//!
//! Everything is also appended to `~/deck-probe.log`, since Game Mode has no
//! terminal to read. The probe reads only; it never touches a save or a
//! game's memory. While `watch` runs it takes F5 and F9 from every X server,
//! so the game doesn't see them.
//!
//! Background: docs/research/steam-deck.md.

mod parse;

use anyhow::{Context as _, bail};
use parse::{Buttons, FRAME_LEN};
use savecore::process::{PlatformProcessProvider, ProcessProvider};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Sender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{AtomEnum, ConnectionExt as _, GrabMode, Keycode, ModMask, Window},
    },
    rust_connection::RustConnection,
};

const UNIT: &str = "bonfire-deck-probe.service";
const SOCKETS: &str = "/tmp/.X11-unix";
/// Name, X keysym, and the keycode an evdev keymap gives it.
const KEYS: [(&str, u32, Keycode); 2] = [("F5", 0xffc2, 71), ("F9", 0xffc6, 75)];

fn main() -> anyhow::Result<()> {
    let command = std::env::args().nth(1);
    match command.as_deref() {
        None | Some("report") => report(&mut Log::open()?),
        Some("watch") => watch(Log::open()?),
        Some("install") => install(),
        Some("uninstall") => uninstall(),
        Some(other) => bail!("unknown command {other}; use report, watch, install or uninstall"),
    }
}

// ---- log ----

struct Log(File);

impl Log {
    fn open() -> anyhow::Result<Self> {
        let path = home()?.join("deck-probe.log");
        let file = OpenOptions::new().create(true).append(true).open(&path);
        Ok(Self(file.with_context(|| {
            format!("failed to open {}", path.display())
        })?))
    }

    fn line(&mut self, text: impl AsRef<str>) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let text = text.as_ref();
        println!("{text}");
        let _ = writeln!(
            self.0,
            "{}.{:03} {text}",
            now.as_secs(),
            now.subsec_millis()
        );
    }
}

fn home() -> anyhow::Result<PathBuf> {
    std::env::home_dir().context("no home directory")
}

// ---- report ----

fn report(log: &mut Log) -> anyhow::Result<()> {
    log.line("== session");
    for line in read("/etc/os-release").lines() {
        if ["PRETTY_NAME=", "VERSION_ID=", "BUILD_ID="]
            .iter()
            .any(|key| line.starts_with(key))
        {
            log.line(line);
        }
    }
    for name in [
        "XDG_CURRENT_DESKTOP",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "GAMESCOPE_WAYLAND_DISPLAY",
        "STEAM_GAME_DISPLAY_0",
    ] {
        let value = std::env::var(name).unwrap_or_else(|_| "(unset)".into());
        log.line(format!("{name}={value}"));
    }
    log.line(format!(
        "kernel.yama.ptrace_scope={} (instant quitout needs 0, or setcap)",
        read("/proc/sys/kernel/yama/ptrace_scope").trim()
    ));
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let env = read(Path::new(&dir).join("gamescope-environment"));
        for line in env.lines().filter(|line| {
            line.starts_with("DISPLAY=") || line.starts_with("GAMESCOPE_WAYLAND_DISPLAY=")
        }) {
            log.line(format!("gamescope-environment: {line}"));
        }
    }

    log.line("== games and saves");
    games(log)?;
    log.line("== X servers");
    for display in displays() {
        log.line(describe_display(&display));
    }
    log.line("== Deck controller");
    let nodes = deck_nodes();
    if nodes.is_empty() {
        log.line("no 28de:1205 hidraw device");
    }
    for node in nodes {
        let opened = match File::open(&node) {
            Ok(_) => "can be opened".to_string(),
            Err(error) => format!("can't be opened: {error}"),
        };
        log.line(format!("{} {opened}", node.display()));
    }
    Ok(())
}

fn games(log: &mut Log) -> anyhow::Result<()> {
    let context = savecore::Context::load(savecore::SettingsOverrides::default())?;
    let found = savecore::api::detect_games(&context)?.games;
    if found.is_empty() {
        log.line("no supported games found");
    }
    for game in found {
        log.line(format!(
            "{} in {}",
            game.slug,
            game.install_dir.as_deref().unwrap_or("?")
        ));
        for save in game.save_candidates {
            log.line(format!(
                "  {} {} {:?}",
                if save.exists { "found  " } else { "missing" },
                save.path,
                save.matched_patterns
            ));
        }
    }
    for line in running_games(&context)? {
        log.line(line);
    }
    Ok(())
}

/// The X server each running game draws on, by two routes: the game's own
/// environment, which Proton's container may have rewritten, and that of
/// Steam's `reaper`, which sits outside the container.
fn running_games(context: &savecore::Context) -> anyhow::Result<Vec<String>> {
    let processes = PlatformProcessProvider.running_processes()?;
    let mut lines = Vec::new();
    for manifest in context.manifests() {
        let Some(ids) = &manifest.ids else { continue };
        let display = |pid: u32| match fs::read(format!("/proc/{pid}/environ")) {
            Ok(environ) => parse::env_value(&environ, "DISPLAY").unwrap_or("(unset)".into()),
            Err(error) => format!("(unreadable: {error})"),
        };
        for process in &processes {
            if ids.proc.iter().any(|hint| process.matches(hint)) {
                lines.push(format!(
                    "running: {} pid {} DISPLAY={}",
                    manifest.slug,
                    process.pid,
                    display(process.pid)
                ));
            }
            let cmdline = fs::read(format!("/proc/{}/cmdline", process.pid)).unwrap_or_default();
            if ids
                .steam
                .is_some_and(|appid| parse::is_reaper(&cmdline, appid))
            {
                lines.push(format!(
                    "running: {} reaper pid {} DISPLAY={}",
                    manifest.slug,
                    process.pid,
                    display(process.pid)
                ));
            }
        }
    }
    Ok(lines)
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

// ---- X servers ----

fn displays() -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(SOCKETS) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| parse::display_of_socket(entry.file_name().to_str()?))
        .collect()
}

fn describe_display(display: &str) -> String {
    let connected = RustConnection::connect(Some(display));
    let (connection, screen) = match connected {
        Ok(connected) => connected,
        Err(error) => return format!("{display} can't connect: {error}"),
    };
    let root = connection.setup().roots[screen].root;
    // gamescope sets these on the first server only.
    let focus = [
        "GAMESCOPE_FOCUS_DISPLAY",
        "GAMESCOPE_KEYBOARD_FOCUS_DISPLAY",
    ]
    .into_iter()
    .filter_map(|name| {
        let value = focus_display(&connection, root, name).ok()??;
        Some(format!("{name}={value}"))
    })
    .collect::<Vec<_>>()
    .join(" ");
    format!("{display} connected {focus}")
}

fn focus_display(
    connection: &RustConnection,
    root: Window,
    name: &str,
) -> anyhow::Result<Option<String>> {
    let atom = connection.intern_atom(true, name.as_bytes())?.reply()?.atom;
    if atom == x11rb::NONE {
        return Ok(None);
    }
    let property = connection
        .get_property(false, root, atom, AtomEnum::ANY, 0, 64)?
        .reply()?;
    Ok(parse::focus_display(&property.value))
}

/// Grabs the keys on `display` and reports each press until the server goes.
fn listen_for_keys(display: &str, tx: &Sender<Message>) -> anyhow::Result<()> {
    let (connection, screen) = RustConnection::connect(Some(display))?;
    let root = connection.setup().roots[screen].root;
    let setup = connection.setup();
    let (first, last) = (setup.min_keycode, setup.max_keycode);
    let mapping = connection
        .get_keyboard_mapping(first, last - first + 1)?
        .reply()?;
    let per_code = usize::from(mapping.keysyms_per_keycode).max(1);

    let mut codes = Vec::new();
    for (name, keysym, usual) in KEYS {
        let mapped = mapping
            .keysyms
            .chunks(per_code)
            .position(|keysyms| keysyms.contains(&keysym))
            .map(|index| first + index as Keycode);
        let code = mapped.unwrap_or(usual);
        // Any modifiers, so Num Lock or Caps Lock doesn't matter.
        let grabbed = connection
            .grab_key(
                false,
                root,
                ModMask::ANY,
                code,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .check();
        let result = match grabbed {
            Ok(()) => "grabbed".to_string(),
            Err(error) => format!("NOT grabbed: {error}"),
        };
        let guess = if mapped.is_none() { " (guessed)" } else { "" };
        tx.send(Message::Note(format!(
            "{display} {name} keycode {code}{guess} {result}"
        )))?;
        codes.push((code, name));
    }
    loop {
        if let Event::KeyPress(press) = connection.wait_for_event()? {
            let key = codes.iter().find(|(code, _)| *code == press.detail);
            if let Some((_, name)) = key {
                tx.send(Message::Press(format!("{name} on X server {display}")))?;
            }
        }
    }
}

// ---- back buttons ----

/// The Deck's own controller: one node for each of its USB interfaces, only
/// one of which sends controller frames.
fn deck_nodes() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
        return Vec::new();
    };
    let mut nodes = entries
        .flatten()
        .filter(|entry| parse::is_deck(&read(entry.path().join("device/uevent"))))
        .map(|entry| Path::new("/dev").join(entry.file_name()))
        .collect::<Vec<_>>();
    nodes.sort();
    nodes
}

fn listen_for_buttons(node: &Path, tx: &Sender<Message>) -> anyhow::Result<()> {
    let mut file = File::open(node)?;
    let mut frame = [0; FRAME_LEN];
    let mut held = Buttons::default();
    let mut started = false;
    loop {
        let read = file.read(&mut frame)?;
        if read == 0 {
            bail!("closed");
        }
        let Some(buttons) = Buttons::parse(&frame[..read]) else {
            continue;
        };
        if !started {
            started = true;
            tx.send(Message::Note(format!(
                "{} sends controller frames",
                node.display()
            )))?;
        }
        for name in buttons.pressed_since(held) {
            tx.send(Message::Press(format!("{name} on {}", node.display())))?;
        }
        held = buttons;
    }
}

// ---- watch ----

enum Message {
    /// Something to write down.
    Note(String),
    /// A key or button went down.
    Press(String),
    /// A listener ended; its source can be tried again.
    Gone(String, String),
}

fn watch(mut log: Log) -> anyhow::Result<()> {
    report(&mut log)?;
    log.line("== watching F5, F9, L4, R4, L5, R5");
    let (tx, rx) = mpsc::channel();
    let mut listening = BTreeSet::new();
    let mut failures = BTreeSet::new();
    let mut games = Vec::new();
    let context = savecore::Context::load(savecore::SettingsOverrides::default())?;
    let mut next_scan = Instant::now();
    loop {
        if Instant::now() >= next_scan {
            next_scan = Instant::now() + Duration::from_secs(2);
            // Steam makes an X server per game, so new ones keep appearing.
            for display in displays() {
                listen(&display.clone(), &mut listening, &tx, move |tx| {
                    listen_for_keys(&display, tx)
                });
            }
            for node in deck_nodes() {
                let source = node.display().to_string();
                listen(&source, &mut listening, &tx, move |tx| {
                    listen_for_buttons(&node, tx)
                });
            }
            let now = running_games(&context)?;
            if now != games {
                for line in &now {
                    log.line(line);
                }
                if now.is_empty() {
                    log.line("no supported game is running");
                }
                for display in displays() {
                    log.line(describe_display(&display));
                }
                games = now;
            }
        }
        let wait = next_scan.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Message::Note(text)) => log.line(text),
            Ok(Message::Press(text)) => {
                log.line(format!("PRESS {text}"));
                notify(&text);
            }
            Ok(Message::Gone(source, why)) => {
                listening.remove(&source);
                let line = format!("{source} stopped: {why}");
                // It is tried again every scan; say why only once.
                if failures.insert(line.clone()) {
                    log.line(line);
                }
            }
            Err(_) => {}
        }
    }
}

fn listen(
    source: &str,
    listening: &mut BTreeSet<String>,
    tx: &Sender<Message>,
    run: impl FnOnce(&Sender<Message>) -> anyhow::Result<()> + Send + 'static,
) {
    if !listening.insert(source.to_string()) {
        return;
    }
    let (source, tx) = (source.to_string(), tx.clone());
    std::thread::spawn(move || {
        let why = run(&tx).err().map(|error| format!("{error:#}"));
        let _ = tx.send(Message::Gone(source, why.unwrap_or_default()));
    });
}

/// Shows the press over the game, which also answers whether Game Mode shows
/// another program's notifications.
fn notify(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        let sent = Command::new("notify-send")
            .args(["-a", "Bonfire probe", "Bonfire heard you", &text])
            .status();
        if !sent.is_ok_and(|status| status.success()) {
            eprintln!("notify-send failed");
        }
    });
}

// ---- background unit ----

fn unit_path() -> anyhow::Result<PathBuf> {
    Ok(home()?.join(".config/systemd/user").join(UNIT))
}

fn install() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let path = unit_path()?;
    fs::create_dir_all(path.parent().context("no unit folder")?)?;
    fs::write(&path, parse::unit(&exe.to_string_lossy()))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", UNIT])?;
    println!("Running. Switch to Game Mode, try the keys, then read ~/deck-probe.log");
    Ok(())
}

fn uninstall() -> anyhow::Result<()> {
    systemctl(&["disable", "--now", UNIT])?;
    fs::remove_file(unit_path()?)?;
    systemctl(&["daemon-reload"])?;
    println!("Removed. ~/deck-probe.log was left in place");
    Ok(())
}

fn systemctl(args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?;
    if !status.success() {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}
