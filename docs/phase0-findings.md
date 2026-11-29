# Phase 0 Findings

Spikes live in [`spikes/`](../spikes), a standalone Cargo workspace excluded from the main build. They are throwaway code: copy ideas out of them, don't depend on them.

| Binary | Question it answers |
| --- | --- |
| `procdump` | What does a running Proton game look like in `/proc`? |
| `hotkey` | Which global-hotkey backend fires while a fullscreen game has focus? |
| `tray` | Can egui/eframe do close-to-tray, and how? |

Build from `spikes/` with `cargo build --bins`. Windows binaries: `cargo build --bins --target x86_64-pc-windows-gnu`.

## Results so far

Tested on: Linux, Hyprland (Wayland), no Steam/Wine installed; and Linux, sway (Wayland), Elden Ring via Proton Experimental. Windows binaries cross-compiled with `x86_64-pc-windows-gnu`, run on Windows with Elden Ring.

### Hotkeys
- `global-hotkey` (X11 backend) registered F5/F9 successfully on a Wayland session by connecting to XWayland (Hyprland and sway). On sway it fired for F5 and F9 **while Elden Ring (Proton, XWayland) had focus**, so the X11 grab covers Proton games on wlroots compositors without the portal.
- **Windows:** `global-hotkey` (RegisterHotKey) fired for F5/F9 in-game.
- sway has no GlobalShortcuts portal (`No such interface "org.freedesktop.portal.GlobalShortcuts"`; xdg-desktop-portal-wlr doesn't implement it), so on wlroots compositors the X11 grab or a compositor keybinding running `savectl` is the only route.
- xdg-desktop-portal GlobalShortcuts v1 works on Hyprland: the session is created and the shortcuts are registered. As expected, Hyprland ignores the preferred trigger (`trigger_description` comes back empty), so the user must bind keys in `hyprland.conf`.
- The portal identifies the app from the launching process, not from anything we pass. Launched from the Claude app, the shortcuts registered as `com.anthropic.Claude:quicksave`. **Implication:** the real app needs an installed `.desktop` file / stable app ID (and ideally launch via it) so shortcut bindings survive restarts and are named sensibly.
- Practical design: register through both backends, de-duplicate activations that arrive within a few hundred ms, and offer `savectl quicksave` / `quickload` for anything else (gamescope, compositors without the portal).

### Tray
- **Strategy A (hide the window) does not work on Wayland.** After close, `ViewportCommand::Visible(false)` was ignored and the window stayed mapped. Expected: Wayland has no "hide toplevel" request.
- **Strategy B (really close, reopen via a new `eframe::run_native`) works on Wayland.** The process and tray survived the close, and the tray "Show" opened a second window. eframe deliberately keeps a thread-local event loop so this is supported.
- **Windows (strategy A, `tray-icon`):** works: hide on close, Show from the tray, Quit. Two gotchas:
  - `tray-icon` opens the menu on *left* click by default, and `TrayIconEvent::Click` fires for both press and release. Matching any left click therefore showed the window twice and dismissed the menu. Fix (applied in the spike, not yet re-tested): `.with_menu_on_left_click(false)` and act only on `button_state: MouseButtonState::Up`. Left click = Show, right click = menu.
  - New tray icons land in the overflow (^) area. Windows doesn't let apps promote themselves; the user has to drag the icon out or enable it under Settings → Personalization → Taskbar → Other system tray icons. Document it in the user guide. Windows remembers that choice per executable path, so installing to a stable location (not running from Downloads) keeps it across updates.
- Recommendation: B on Linux, A on Windows (the Win32 tray needs the event loop pumping, which B would stop between windows).
- Linux tray backend: use `ksni` (pure D-Bus StatusNotifierItem). `tray-icon` on Linux needs GTK plus libappindicator/libayatana-appindicator, which isn't installed here and is one more runtime dependency to ship.
- **sway + waybar (with `tray`):** icon visible; close → tray click reopened the window; Quit exited. Strategy B confirmed with a real tray host.
- No tray host was running on the Hyprland machine (`ServiceUnknown` for `StatusNotifierWatcher`; waybar has no `tray` module enabled). The SNI item itself worked when driven over D-Bus. **Implication:** the app must stay fully usable without a tray (GNOME without the AppIndicator extension is the same case), e.g. fall back to "closing the window quits" with a one-time notice.

### eframe upgrade note
- eframe 0.37 replaced `App::update(ctx, frame)` with `App::logic(ctx, frame)` + `App::ui(ui, frame)`, and panels now `show(ui, ...)` instead of `show(ctx, ...)`. Budget for this when upgrading `saveui` from 0.29.

### Proton process detection (confirmed, Elden Ring on sway)
- The game process's `/proc/<pid>/exe` is `.../Proton - Experimental/files/lib/wine/i386-unix/wine64-preloader`, so **today's exe-basename match never detects a Proton game**.
- `comm` is `eldenring.exe` (fits in 15 chars; longer names such as `DarkSoulsRemastered.exe` will be truncated to `DarkSoulsRemast`).
- `argv[0]` is a Windows path: `S:\steamapps\common\ELDEN RING\Game\eldenring.exe`. Basename extraction must split on `\` as well as `/`.
- Launcher chain seen: `steam-runtime-launch-client` → `steam-runtime-supervisor` → `reaper SteamLaunch AppId=1245620 …` → `srt-bwrap` → `pv-adverb` → `python3 proton waitforexitandrun …/start_protected_game.exe` → `wine-preloader` (`comm` `steam.exe`) → `eldenring.exe`.
- **Detection design:** match `argv[0]` basename (split on `/` and `\`, case-insensitive) first, then `comm` as a 15-char prefix, then `exe`. Separately, the `reaper` process with `AppId=<steam app id>` in argv is a reliable "game session is running" signal (it exists from launch to exit, including the EAC launcher stage) and doesn't depend on exe names; worth using as a secondary signal keyed on the manifest's Steam app ID. Don't substring-match full argv for exe names: the wrapper processes all contain `start_protected_game.exe`.

### Elden Ring save behavior
- **Restore at the title screen works without restarting the game**, with a precise window. Sequence after "press any button": "checking save data" toast → server login → message box the player must dismiss → "updating save data" toast. A restore lands as long as it finishes **before the "updating save data" toast**; after that the game writes its in-memory state back. Quickload UX: "go to the title screen, press F9, then continue".
- **Steam Cloud:** the reference tool (EldenRing-Save-Manager v1.73) has no cloud-specific logic. It backs up `ER0000.sl2` (or `.co2`) only and restores by copying that file over the existing one, leaving `steam_autocloud.vdf`, `GraphicsConfig.xml` and `ER0000.sl2.bak` alone, and it archives the current save before every restore. In practice that avoids cloud trouble on a single PC: Steam sees a changed local file and uploads it; conflicts only arise when another machine also changed the cloud copy. It also rewrites the SteamID inside imported saves (relevant to the SteamID-mismatch work).
- **Bug in our restore (fixed in Phase 1):** backup zipped the *whole* save directory and restore swapped the whole directory for the snapshot's contents. That put back stale copies of `steam_autocloud.vdf` and `GraphicsConfig.xml` and deleted any file created since the backup. On Windows the directory rename would also likely fail while the game (or Steam) has files open, which is exactly the title-screen quickload case. Now backups hold only pattern-matched save files, and restore writes them one at a time (temp file + rename, falling back to an in-place write), rolls back on failure, and leaves everything else in the directory alone.
- **Torn copies during autosave:** not tested; handled by design (wait until size/mtime are stable, copy, re-check, retry; optionally verify per-slot checksums).

## Still to do (needs you / real hardware)

1. ~~**Proton process detection.**~~ Done (see above).
2. **Hotkeys while a game has focus.** Run `cargo run --bin hotkey`, focus a game in fullscreen, press F5/F9, then check the log for which backend (`[global-hotkey]` or `[portal]`) fired. On Hyprland, first add:
   ```
   bind = , F5, global, <app-id>:quicksave
   bind = , F9, global, <app-id>:quickload
   ```
   using the app ID shown by `hyprctl globalshortcuts`. Matrix: Windows, X11, KDE Wayland, GNOME Wayland, Hyprland.
3. **Tray on Windows and on a desktop with a tray host.** `cargo run --bin tray -- hide` on Windows; `cargo run --bin tray -- reopen` on KDE, or GNOME with the AppIndicator extension. Check that the icon is visible, Show works, and Quit exits.
4. **Per-game save behavior** for the other games (Elden Ring done, see above): restore window at the title screen, and whether anything besides the save file in the save directory matters.
5. ~~Pick a license~~ Done: MIT OR Apache-2.0.
