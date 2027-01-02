//! The parts that read bytes and text, apart so they can be tested anywhere.

/// Every frame the Deck's controller sends is this long.
pub const FRAME_LEN: usize = 64;

/// The back buttons. Steam gives them to no game unless the player maps
/// them, so they are free by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons {
    held: [bool; 4],
}

impl Buttons {
    const NAMES: [&str; 4] = ["L4", "R4", "L5", "R5"];

    /// Reads a controller state frame; `None` for any other. The layout is
    /// from the kernel's `drivers/hid/hid-steam.c`
    /// (`steam_do_deck_input_event`).
    pub fn parse(frame: &[u8]) -> Option<Self> {
        const DECK_STATE: u8 = 9;
        if frame.len() != FRAME_LEN || frame[..3] != [1, 0, DECK_STATE] {
            return None;
        }
        let bit = |byte: usize, bit: u8| frame[byte] & (1 << bit) != 0;
        Some(Self {
            held: [bit(13, 1), bit(13, 2), bit(9, 7), bit(10, 0)],
        })
    }

    pub fn pressed_since(self, before: Self) -> Vec<&'static str> {
        (0..4)
            .filter(|&index| self.held[index] && !before.held[index])
            .map(|index| Self::NAMES[index])
            .collect()
    }
}

/// Whether a hidraw device's `uevent` is the Deck's own controller.
pub fn is_deck(uevent: &str) -> bool {
    uevent
        .lines()
        .filter_map(|line| line.strip_prefix("HID_ID="))
        .any(|id| id.to_ascii_uppercase().ends_with(":000028DE:00001205"))
}

/// A variable in `/proc/<pid>/environ`.
pub fn env_value(environ: &[u8], name: &str) -> Option<String> {
    environ.split(|byte| *byte == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        Some(String::from_utf8_lossy(value).into_owned())
    })
}

/// Whether `/proc/<pid>/cmdline` is Steam's `reaper SteamLaunch AppId=…` for
/// `appid`, the outermost process of a running game.
pub fn is_reaper(cmdline: &[u8], appid: u32) -> bool {
    let app = format!("AppId={appid}");
    let mut args = cmdline.split(|byte| *byte == 0);
    args.next()
        .is_some_and(|program| program.ends_with(b"reaper"))
        && args.next() == Some(b"SteamLaunch")
        && args.next() == Some(app.as_bytes())
}

/// `X1` in `/tmp/.X11-unix` is the server `:1`.
pub fn display_of_socket(name: &str) -> Option<String> {
    let number = name.strip_prefix('X')?.parse::<u32>().ok()?;
    Some(format!(":{number}"))
}

/// gamescope stores a display's name as if its text were an array of C
/// `long`s, so only the first four bytes arrive whole: enough for `:0` to
/// `:99`.
pub fn focus_display(property: &[u8]) -> Option<String> {
    let text = property.get(..4)?.split(|byte| *byte == 0).next()?;
    let text = std::str::from_utf8(text).ok()?;
    text.strip_prefix(':')?.parse::<u32>().ok()?;
    Some(text.to_string())
}

/// The systemd unit. Both Plasma and Game Mode start
/// `graphical-session.target`; Game Mode has no XDG autostart.
pub fn unit(exe: &str) -> String {
    let exe = exe
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!(
        "[Unit]\n\
         Description=Bonfire Steam Deck probe\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target\n\n\
         [Service]\n\
         ExecStart=\"{exe}\" watch\n\
         Restart=on-failure\n\n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(set: &[(usize, u8)]) -> [u8; FRAME_LEN] {
        let mut frame = [0; FRAME_LEN];
        frame[..4].copy_from_slice(&[1, 0, 9, 60]);
        for &(byte, bit) in set {
            frame[byte] |= 1 << bit;
        }
        frame
    }

    #[test]
    fn reads_each_back_button_and_only_new_presses() {
        let none = Buttons::parse(&frame(&[])).unwrap();
        for (at, name) in [
            ((13, 1), "L4"),
            ((13, 2), "R4"),
            ((9, 7), "L5"),
            ((10, 0), "R5"),
        ] {
            let held = Buttons::parse(&frame(&[at])).unwrap();
            assert_eq!(held.pressed_since(none), [name]);
            assert!(held.pressed_since(held).is_empty());
            assert!(none.pressed_since(held).is_empty());
        }
        // The A button.
        let a = Buttons::parse(&frame(&[(8, 7)])).unwrap();
        assert!(a.pressed_since(none).is_empty());
    }

    #[test]
    fn skips_other_frames() {
        let mut battery = frame(&[(13, 1)]);
        battery[2] = 4;
        assert_eq!(Buttons::parse(&battery), None);
        assert_eq!(Buttons::parse(&frame(&[])[..8]), None);
    }

    #[test]
    fn finds_the_deck_and_the_game() {
        assert!(is_deck("DRIVER=hid-steam\nHID_ID=0003:000028DE:00001205\n"));
        assert!(!is_deck("HID_ID=0003:000028DE:00001142\n"));

        let environ = b"OLD_DISPLAY=:7\0DISPLAY=:1\0HOME=/home/deck\0";
        assert_eq!(env_value(environ, "DISPLAY").as_deref(), Some(":1"));
        assert_eq!(env_value(environ, "WAYLAND_DISPLAY"), None);

        let reaper =
            b"/home/deck/.local/share/Steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=1245620\0--\0";
        assert!(is_reaper(reaper, 1245620));
        assert!(!is_reaper(reaper, 124562));
    }

    #[test]
    fn reads_display_names() {
        assert_eq!(display_of_socket("X12").as_deref(), Some(":12"));
        assert_eq!(display_of_socket("X1_"), None);
        assert_eq!(focus_display(b":1\0\x7f\0\0\0\0").as_deref(), Some(":1"));
        assert_eq!(focus_display(b":12\0").as_deref(), Some(":12"));
        assert_eq!(focus_display(b""), None);
    }

    #[test]
    fn the_unit_quotes_the_path() {
        let unit = unit("/home/deck/my 100%/deck-probe");
        assert!(unit.contains("ExecStart=\"/home/deck/my 100%%/deck-probe\" watch\n"));
    }
}
