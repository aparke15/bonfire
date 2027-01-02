# Bonfire on the Steam Deck

Can Bonfire be used on a Steam Deck, and in Game Mode in particular? **Yes, without Decky or root, once Bonfire listens in the right place.** Game Mode doesn't block hotkeys: a key grab on the game's own X server fired over Dark Souls III. Bonfire listens on `$DISPLAY` only, which isn't that server. Finding the saves needs nothing new.

"Measured" below means seen on a Deck, "read" means read in the source or packages SteamOS ships, and "open" means not answered yet.

## Measured on a Deck

One OLED Deck on SteamOS 3.7.21, with [the probe](#the-probe) running as a systemd user unit. Game Mode was tested on 2027-01-02 with Dark Souls III running and L4 mapped to F5 in Steam Input.

| Question | Result |
| --- | --- |
| Does a key grab fire in Game Mode? | **Yes.** Both L4 presses in the game arrived as F5 on `:1`, within 2 ms of the button itself |
| Which X server is the game's? | `:1`. `GAMESCOPE_KEYBOARD_FOCUS_DISPLAY` on `:0`, the `reaper`'s `DISPLAY` and the game's `DISPLAY` all said so. Steam's own is `:0` |
| Can the back buttons be read directly? | **Yes.** L4, R4, L5 and R5 all came through `/dev/hidraw3`, while Steam had it open too |
| Does a user unit start in Game Mode? | Yes, and it ran for hours without a restart. It had no `DISPLAY` in its environment |
| Do notifications show? | **None was seen.** `steam_notif_daemon` got all ten and Steam logged opening each one, but nobody saw one over the game |
| Are saves found? | Yes, folders and files for all five installed games, in both modes. All are on the internal drive, so the SD card is unchecked |
| Is instant quitout allowed? | No, `kernel.yama.ptrace_scope` is 1 |
| Does beta.6's `saveui` start? | It can't: glibc there is 2.41 |

Not tested: an actual quicksave or quickload, F9, sounds, another game, another controller, and a newer SteamOS.

In Desktop Mode the probe was refused F5 and F9 on `:0`. It asks for each key with any modifier, which X11 refuses if a single combination is taken, and KDE has shortcuts on both keys. Bonfire asks for the plain key only, so this says nothing about Bonfire on the desktop.

Looked at on 2027-01-01: SteamOS 3.9 packages from Valve's mirror (stable is 3.9.10), gamescope 3.16.30.2, Bonfire 0.1.0-beta.6.

## What works and what doesn't

| | Desktop Mode | Game Mode |
| --- | --- | --- |
| Starting the app | SteamOS 3.9 and later only, see [glibc](#the-release-needs-a-very-new-glibc) | same |
| Finding games and saves | works (measured) | works (measured) |
| Hotkeys | should work as on KDE | not today, but they can, see [Hotkeys](#hotkeys-in-game-mode) |
| `savectl quicksave` / `quickload` | should work | should work, but nothing there can run it from a button |
| Sounds | should work | should work (`paplay` or `pw-play`); open |
| Notifications | should work | don't count on them: Steam accepts them, but none was seen |
| Overlay banners | Windows only today | see [later](#later) |
| Instant quitout | refused by default | refused by default |
| Tray, start on login | should work | neither exists |

## The release needs a very new glibc

Read: beta.6's `saveui` needs glibc 2.43. Valve's mirror has 2.41 for SteamOS 3.8, 2.43 for 3.9 and 2.44 for the 3.10 preview, and the 3.7.21 Deck above has 2.41. So it starts on an updated Deck with no room to spare, and not on one still on 3.8 or older. `savectl` needs only 2.34.

One function causes it: `atan2f`, which got a new version in 2.43. Everything else in `saveui` needs at most 2.35 (two weak 2.39 symbols don't stop it from starting). The build picks the new version up because the release runs on `ubuntu-latest`, so the next runner upgrade could lock out every Deck.

**Fix:** build the Linux release on a pinned older runner such as `ubuntu-24.04` (glibc 2.39). This is worth doing whatever happens with the rest; it affects every distribution older than the runner.

## Hotkeys in Game Mode

The user guide and roadmap say Game Mode blocks global hotkeys. That is wrong: the probe's grab fired there. What goes wrong is where Bonfire listens:

1. gamescope hands every key to the window in focus, through that window's X server (`wlserver_key` → `wlr_seat_keyboard_notify_key`). Keys from Steam Input take the same path (`InputEmulation.cpp`). A key grab on that server fires (measured).
2. Game Mode runs more than one X server. The session starts two and sets `STEAM_MULTIPLE_XWAYLANDS=1`, "xwayland isolation per-game in Steam", and gamescope makes more when Steam asks (`GAMESCOPE_CREATE_XWAYLAND_SERVER`).
3. Bonfire grabs keys through `global-hotkey`, which connects to `$DISPLAY` and nothing else. A background service has no `$DISPLAY` in Game Mode at all (measured), and Steam's own is `:0`, while the game's keys go to `:1`.

The shortcut portal is no way around this: Game Mode's two portal backends don't offer `GlobalShortcuts`.

### Two ways to hear a button

Both worked on the Deck.

| | A. Grab the key on the game's X server | B. Read the back buttons directly |
| --- | --- | --- |
| How | Player maps L4 to F5 in the game's Steam Input layout; Bonfire grabs F5 on the game's server | Bonfire reads the Deck's controller from `/dev/hidraw*` |
| Setup for the player | once per game, and in each action set of the layout | none |
| Permission | none | none: Steam's udev rules open the device to the logged-in user |
| Works with other controllers | yes, and with a keyboard | no, each needs its own reader |
| Risk | finding the right server | a button mapped to something else does both; opening the device turns off the kernel's own gamepad while Steam isn't running |

The action sets matter: in the Dark Souls III layout tested, L4 sent F5 in "Game" but still Y in "Menu", so a quickload from a menu would need the mapping there too.

**Recommended: A first.** It fits the hotkeys Bonfire has, its settings and its "only while a game runs" rule, and covers docked play. B is a good second step, since it needs no setup.

For A, Bonfire has to find the game's server. gamescope names the one with the keyboard on the first server's root window (`GAMESCOPE_KEYBOARD_FOCUS_DISPLAY`). The `DISPLAY` of the game's `reaper` process is the fallback. The probe does without either: it grabs on every server in `/tmp/.X11-unix`, which also worked. `global-hotkey` can't be told which server to use, so Linux needs a small grab of its own with `x11rb`, which is already in the tree. The probe has one.

### Telling the player it worked

Since notifications can't be relied on in Game Mode, feedback has to come from Bonfire's sounds, which are on by default. Whether they are heard over a game there is open, and is the next thing to check.

## Running in the background

Read: Game Mode has no tray, and nothing there runs XDG autostart entries. Without a tray, `saveui --minimized` waits three seconds and opens its window, and closing the window quits the app. So Bonfire can't sit in the background there today.

A systemd user unit wanted by `graphical-session.target` starts in both modes (measured), and needs no root. It needs a mode of `saveui` that runs the hub and hotkeys with no window and no tray. The window can still be opened by adding Bonfire to Steam as a non-Steam game: the single-instance check sends "show" to the background copy. **That copy would then open the window on its own `$DISPLAY`, not the one Steam gave the second launch**, so the request has to carry the display, or the window has to be a separate process.

The window's smallest size, 760×480, fits the Deck's 1280×800. There is no controller navigation; the trackpad and touchscreen act as a mouse.

## Saves and quitout

- **SD card:** games there keep their Proton files in the card's own `steamapps/compatdata`, according to guides and player reports. `{steamLibrary}` already means the library the game is in, so the paths should resolve.
- **Steam Cloud:** playing on a PC and a Deck makes cloud conflicts after a quickload more likely than on one machine. The user guide should say so.
- **Instant quitout:** SteamOS's kernel has Yama active, and `ptrace_scope` is 1 on the Deck checked, so quitout is refused. The guide's `setcap` and `sysctl` both need a sudo password, which a Deck doesn't have until the player sets one. SteamOS updates keep the home folder, so `setcap` on `~/.local/bin/saveui` should last until Bonfire itself is updated.

## The probe

`spikes/deck-probe` is one static file, so it runs on any SteamOS. It reads only: no save and no game memory is touched. While it watches, it takes F5 and F9, so the game doesn't get them.

Build it on Windows:

```sh
rustup target add x86_64-unknown-linux-musl --toolchain 1.95.0
cd spikes
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo +1.95.0 build --release -p deck-probe --target x86_64-unknown-linux-musl
```

On the Deck, in Desktop Mode, copy `target/x86_64-unknown-linux-musl/release/deck-probe` to the home folder, then in Konsole:

```sh
chmod +x ~/deck-probe
~/deck-probe            # prints what it finds
~/deck-probe install    # watches in the background, in both modes
```

Then:

1. Switch to Game Mode. In a supported game's controller settings, map **L4** to the **F5** key. Leave R4, L5 and R5 alone.
2. Start the game, and press L4, R4, L5 and R5 once each. Note whether "Bonfire heard you" shows up over the game.
3. Go back to Desktop Mode, keep `~/deck-probe.log`, and run `~/deck-probe uninstall`.

| Question | Answer in the log |
| --- | --- |
| Does a grab fire in Game Mode? (A) | `PRESS F5 on X server :N` after L4 |
| Which server is the game's, and who knows? | whether that `:N` matches `GAMESCOPE_KEYBOARD_FOCUS_DISPLAY`, the reaper's `DISPLAY` and the game's |
| Can the back buttons be read while Steam runs? (B) | `PRESS R4 on /dev/hidrawN` |
| Does a user unit start in Game Mode? | `== watching` appears a second time, after switching |
| Are saves found, on the SD card too? | `found` lines under `== games and saves` |
| Is quitout refused? | `kernel.yama.ptrace_scope=` |

Both fired, so the fallback, a Decky plugin that runs `savectl`, isn't needed.

## First slice

1. Pin the release's Linux runner. Independent of the rest.
2. Grab the keys on the game's X server, on Linux only.
3. Check that the sounds are heard over a game in Game Mode.
4. Add the background mode and its systemd unit, with a switch in Settings.
5. Correct the user guide and roadmap, which say Game Mode blocks hotkeys: how to map the back buttons, and the Deck's quitout steps.

### Later

- Banners over the game: gamescope draws any window marked `GAMESCOPE_EXTERNAL_OVERLAY`, but picks one, and its performance overlay uses the same mark. SteamOS 3.10 improves support for third-party overlays.
- Reading the back buttons directly (B), for no setup at all.

## Sources

- [gamescope](https://github.com/ValveSoftware/gamescope) at 3.16.30.2: `src/wlserver.cpp`, `src/InputEmulation.cpp`, `src/steamcompmgr.cpp`
- [SteamOS packages](https://steamdeck-packages.steamos.cloud/archlinux-mirror/), 3.9 branch: `gamescope` (session scripts and units), `xdg-desktop-portal-gamescope`, `xdg-desktop-portal-holo`, `steam_notif_daemon`, `steam-jupiter-stable` (udev rules), `steamos-customizations-jupiter`, `linux-neptune-618-headers` and `linux-neptune-72-headers` (kernel config), `glibc`
- [`hid-steam.c`](https://github.com/torvalds/linux/blob/v6.16/drivers/hid/hid-steam.c) in Linux 6.16: the controller's frame layout
- [Steam Deck announcements](https://steamcommunity.com/app/1675200/announcements/): SteamOS versions, 3.10's overlay note
- [GamingOnLinux](https://www.gamingonlinux.com/guides/view/how-to-find-where-steam-stores-proton-game-files/page=1/): Proton files of games on the SD card
