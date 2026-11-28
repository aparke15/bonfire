# Phase 0 Findings

Spikes live in [`spikes/`](../spikes), a standalone Cargo workspace excluded from the main build. They are throwaway code: copy ideas out of them, don't depend on them.

| Binary | Question it answers |
| --- | --- |
| `procdump` | What does a running Proton game look like in `/proc`? |
| `hotkey` | Which global-hotkey backend fires while a fullscreen game has focus? |
| `tray` | Can egui/eframe do close-to-tray, and how? |

Build from `spikes/` with `cargo build --bins`. Windows binaries: `cargo build --bins --target x86_64-pc-windows-gnu`.

## Results so far

Tested on: Linux, Hyprland (Wayland), no Steam/Wine installed. Windows code paths type-check but have not been run.

### Hotkeys
- `global-hotkey` (X11 backend) registered F5/F9 successfully on a Wayland session by connecting to XWayland. **Untested:** whether it fires while a Proton game (an XWayland window) has focus. If it does, it covers most Linux players without needing the portal.
- xdg-desktop-portal GlobalShortcuts v1 works on Hyprland: the session is created and the shortcuts are registered. As expected, Hyprland ignores the preferred trigger (`trigger_description` comes back empty), so the user must bind keys in `hyprland.conf`.
- The portal identifies the app from the launching process, not from anything we pass. Launched from the Claude app, the shortcuts registered as `com.anthropic.Claude:quicksave`. **Implication:** the real app needs an installed `.desktop` file / stable app ID (and ideally launch via it) so shortcut bindings survive restarts and are named sensibly.
- Practical design: register through both backends, de-duplicate activations that arrive within a few hundred ms, and offer `savectl quicksave` / `quickload` for anything else (gamescope, compositors without the portal).

### Tray
- **Strategy A (hide the window) does not work on Wayland.** After close, `ViewportCommand::Visible(false)` was ignored and the window stayed mapped. Expected: Wayland has no "hide toplevel" request.
- **Strategy B (really close, reopen via a new `eframe::run_native`) works on Wayland.** The process and tray survived the close, and the tray "Show" opened a second window. eframe deliberately keeps a thread-local event loop so this is supported.
- Recommendation: B on Linux, A on Windows (the Win32 tray needs the event loop pumping, which B would stop between windows).
- Linux tray backend: use `ksni` (pure D-Bus StatusNotifierItem). `tray-icon` on Linux needs GTK plus libappindicator/libayatana-appindicator, which isn't installed here and is one more runtime dependency to ship.
- No tray host was running on this machine (`ServiceUnknown` for `StatusNotifierWatcher`; waybar has no `tray` module enabled). The SNI item itself worked when driven over D-Bus. **Implication:** the app must stay fully usable without a tray (GNOME without the AppIndicator extension is the same case), e.g. fall back to "closing the window quits" with a one-time notice.

### eframe upgrade note
- eframe 0.37 replaced `App::update(ctx, frame)` with `App::logic(ctx, frame)` + `App::ui(ui, frame)`, and panels now `show(ui, ...)` instead of `show(ctx, ...)`. Budget for this when upgrading `saveui` from 0.29.

### Proton process detection
- Not confirmed yet: no game or Wine here. `procdump` prints, for each Wine-ish process, the `/proc/<pid>/exe` basename (what `savecore::process` matches today) next to `comm` and `argv[0]`, and which of them would match each known game executable.

## Still to do (needs you / real hardware)

1. **Proton process detection.** With a game running on Linux:
   ```sh
   cd spikes && cargo run --bin procdump -- elden
   ```
   Expected if the suspicion is right: `exe` is `wine64-preloader` (or similar) and `MATCH` lines only show `comm=true` and/or `argv0=true`.
2. **Hotkeys while a game has focus.** Run `cargo run --bin hotkey`, focus a game in fullscreen, press F5/F9, then check the log for which backend (`[global-hotkey]` or `[portal]`) fired. On Hyprland, first add:
   ```
   bind = , F5, global, <app-id>:quicksave
   bind = , F9, global, <app-id>:quickload
   ```
   using the app ID shown by `hyprctl globalshortcuts`. Matrix: Windows, X11, KDE Wayland, GNOME Wayland, Hyprland.
3. **Tray on Windows and on a desktop with a tray host.** `cargo run --bin tray -- hide` on Windows; `cargo run --bin tray -- reopen` on KDE, or GNOME with the AppIndicator extension. Check that the icon is visible, Show works, and Quit exits.
4. **Per-game save behavior** (in-game, for each supported game):
   - Copy the save directory while the game is autosaving. Does the copy ever come out torn (fails to load)?
   - Restore at the title screen, then load. Does the game pick up the restored save without a restart?
   - Does Steam Cloud overwrite a restored save on next launch?
5. ~~Pick a license~~ Done: MIT OR Apache-2.0.
