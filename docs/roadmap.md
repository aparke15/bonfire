# v1 Roadmap

Target for v1: a full practice tool (manual backups, quicksave/quickload hotkeys, tray app, auto-backup) for the FromSoft catalog, on Linux (Proton) and Windows, distributed through GitHub Releases built by CI.

Order: 0 → 1 → (2 and 3 in parallel) → 4 and 5 → 6 → 7. The CI part of phase 6 can start right after phase 1.

## Risks

1. **Global hotkeys on Wayland.** Windows and X11 are straightforward (`global-hotkey` crate). On Wayland, global shortcuts only work through the desktop's shortcut portal (`xdg-desktop-portal` GlobalShortcuts), and support varies: KDE has it, newer GNOME has it, some compositors don't. Steam Deck Game Mode (gamescope) doesn't block hotkeys, but it gives games an X server of their own, where `global-hotkey` doesn't listen; Bonfire takes the keys there itself. Fallback: `savectl quicksave` / `savectl quickload` work standalone, so they can be bound in the desktop's own shortcut settings.
2. **Quickload means writing saves while the game is running.** FromSoft games only read the save file at the title screen; the practice workflow is quit to title → restore → load. Restore policy: block restores while the game runs by default, allow it for quickload, and make the "quit to title first" step explicit.
3. **Tray support in egui/eframe is fiddly** (hide to tray, show again, quit from tray). Keep egui, but spike it in phase 0.

## Phase 0: Spikes and checks

Spikes and results so far: [phase0-findings.md](phase0-findings.md).

- [ ] Hotkey spike on Windows, X11, KDE Wayland and GNOME Wayland, with a Proton game focused in fullscreen. (Works in-game on Windows and on sway via the X11 grab; registration verified on Hyprland. KDE, GNOME pending.)
- [x] Tray + egui spike: hide to tray, show again, quit from tray, on both OSes. (Linux on sway + waybar: hide fails, close-and-reopen works. Windows: hide works; left-click fix pending re-test.)
- [x] Confirm the suspected Proton process-detection bug. Confirmed: `/proc/<pid>/exe` is `wine64-preloader`; match on the `argv[0]` basename (a Windows path), then `comm`. See [phase0-findings.md](phase0-findings.md).
- [ ] Per game: verify behavior when copying a save while the game is writing it, and when restoring at the title screen. (Elden Ring done: restore works at the title screen until the "updating save data" toast. Torn copies handled by design in Phase 3.)
- [x] Add a LICENSE (MIT OR Apache-2.0).

## Phase 1: Core foundation (blocks everything else)

- [x] Shared context object (settings, manifests, Steam install, process provider) resolved once per call; collapse the duplication in `savecore::api` and slim the `*Options` structs. (`savecore::Context`; requests are `BackupRequest` / `RestoreRequest`.)
- [x] Versioned on-disk `SnapshotMetadata`, separate from API response types. Fields: kind (manual / quick / auto / safety), label and notes, SteamID, per-file hashes, app version.
- [x] Default backup root in a proper data directory (`directories` crate); store paths relative to the backup root.
- [x] Lock file on the backup root so the desktop app, CLI and auto-backup can't write concurrently.
- [x] Fix snapshot inconsistencies: `backup --out` writes no metadata; listing and restore treat missing metadata differently; snapshot IDs are checked against the current directory first.
- [x] Restore file by file instead of swapping the whole save directory: never delete files the snapshot doesn't contain (`steam_autocloud.vdf`, `GraphicsConfig.xml`, `.bak`), and don't depend on renaming a directory the game may have open (Windows). Backups now contain only files matching the save patterns.
- [x] Proton-aware process detection: match `argv[0]` and `comm`, not just the exe link.
- [x] `savecore` tests: stop reading the real config file and env vars, stop writing to `savecore/backups`, share fixtures.
- [x] Upgrade `zip`, `sysinfo`, `eframe`; remove dead code and unused dependencies (`thiserror`, `directories` until used, `compression` config key, `steam::find()`, `ProcfsProcessProvider`, duplicate `activity_warnings_for_manifest`); remove the `shellexpand::full(..).unwrap()` panic.
- [ ] On Windows, check a restore at the title screen with the game running: if renaming over the save is refused, restore falls back to writing in place; confirm which path the game allows.

Snapshots made before Phase 1 (no `format_version`) are listed as unsupported and can't be restored.

## Phase 2: Game coverage

Sources and confidence per game: [game-saves.md](game-saves.md).

- [x] Manifests for DS1R, DS2 SotFS, DS3, Sekiro, Elden Ring, AC6, Nightreign and Lies of P, with Windows and Proton paths. Include `.bak` files and Seamless Co-op `.co2` saves. (Per-account folders come in three spellings: decimal SteamID64, hex SteamID64 for DS2/DS3, 32-bit account ID for DS1R/Lies of P. Lies of P saves in its install folder.) Checked against PCGamingWiki, save tools and real paths on GitHub, not on installs; unverified: the AC6 and Nightreign folder spelling (decimal inferred) and the Lies of P process name. Real-install checks are in Phase 7.
- [x] User-supplied manifest that overrides the built-in one, validated on load. (`games.json` next to `config.toml`, or `paths.manifests`.)
- [x] Warn when the snapshot's SteamID doesn't match the restore target. (Non-blocking.)
- [x] Warn that Steam Cloud may overwrite a restored save. (Non-blocking; raised when the target has `steam_autocloud.vdf`.)

## Phase 3: Practice features in the core

- [x] Quick slots: quicksave / quickload per game, N rotating quick slots, a "current slot" pointer. (`api::quicksave` / `quickload` / `select_quick`; pointer in `<backup root>/<game>/quick.json`; the newest `[retention] quick` quicksaves are the slots.)
- [x] Safe copy of saves the game may be writing: hash, wait, re-hash, retry until stable. (`savecore::stable`: size/mtime checked around each read, two matching reads 100 ms apart, 10 s timeout. Save formats aren't parsed.)
- [x] Restore-while-running policy (see risk 2). (Blocking `GameRunning` warning unless `RestoreRequest.allow_while_running`, which quickload and `restore --allow-running` set; then a `RestoringWhileRunning` note about the title screen.)
- [x] Auto-backup: watch save files (`notify`, debounced) plus a backup when the game exits (process watching). (`savecore::watch::AutoBackup`, `savectl watch`; skips snapshots whose files match an existing one.)
- [x] Retention per kind (e.g. last 20 auto, last 10 quick); never prune manual saves. (`[retention]` quick 10, auto 20, safety 10; the current quicksave is never pruned.)
- [x] Cheap integrity checks: cache hashes or compute on demand instead of on every listing. (Done in Phase 1: listing never hashes; `show-snapshot` and restore verify.)

## Phase 4: Desktop app (rebuild `saveui`)

- [x] Single process owning tray, hotkeys and auto-backup; close-to-tray; single instance. (Linux: window closes and reopens from the tray, ksni; Windows: window hides, tray-icon. Single instance via a lock file plus a loopback "show" message.)
- [x] Hotkey bindings in settings; ~~optional sound cue~~ desktop notification on quicksave/quickload. (A sound library would pull in ALSA headers on Linux and break the dependency-free CI build; notifications go over D-Bus / WinRT instead.)
- [x] Snapshot browser with labels, kinds and filters.
- [x] SteamID picker.
- [x] Settings editor (writes `config.toml`, keeps comments; app options in `[app]`).
- [x] Human-readable warnings instead of debug output.
- [x] Restore confirmation tied to the exact plan that was previewed.
- [x] Optional start on login (XDG autostart / `Run` key).
- [ ] Not yet exercised: clicking through the window (only the main view was checked on Hyprland), the tray on Windows and on a Linux tray host, hotkeys in-game through the app, the portal binding flow on KDE/GNOME, notifications on Windows, start on login.

## Phase 5: CLI parity

- [x] `quicksave`, `quickload`, `label`, `prune` commands. (Done in Phase 3, plus `quick` to pick the slot and `watch`.)
- [x] Expose `--config` / `--backup-root`. (Done in Phase 1.)
- [x] Human-readable output for `detect`. (Done in Phase 1.)

## Phase 6: Release engineering

- [x] GitHub Actions CI: fmt, clippy, tests on Linux and Windows runners (`.github/workflows/ci.yml`, toolchain pinned to 1.95.0, no apt packages: every X11/Wayland/GL library is loaded at run time). Running on GitHub since PR #3, green on both runners. The `savecore::api` and `savecore::watch` tests are skipped on Windows because their fixture is Proton-shaped and the Windows manifests resolve through the real `%APPDATA%`; injecting the platform environment through `Context` would let them run there.
- [x] Release workflow on tag: Linux x86_64 tarball (optionally AppImage) and Windows zip, with SHA-256 checksums, attached to a GitHub Release (`.github/workflows/release.yml`; no AppImage yet). Not yet exercised by a real tag. The Linux build runs on `ubuntu-24.04`, so it needs glibc 2.39 or newer at most; `ubuntu-latest` made it need 2.43, which SteamOS 3.8 and older don't have.
- [x] Versioning, CHANGELOG, app icon. (One workspace version; the release workflow refuses tags that don't match it. Icon drawn as SVG, rendered for the window, tray, Linux icon theme and the Windows exe.)
- [x] Ship `packaging/linux/*.desktop` in the Linux release archive, with icons and a per-user `install.sh`.
- [x] User guide: install, hotkeys, Wayland caveats, Steam Cloud, the quickload workflow, pinning the tray icon out of the Windows overflow area ([docs/user-guide.md](user-guide.md)).
- [x] Decide on Windows code signing, or document the SmartScreen warning for unsigned builds. Default taken: ship unsigned and document SmartScreen (user guide). Revisit before 1.0 if beta testers find the warning off-putting: free signing for open-source projects (e.g. the SignPath Foundation) or a paid certificate would remove it.

## Phase 7: Validation and beta

- [ ] Real-machine matrix: Windows; Linux on X11, KDE Wayland, GNOME Wayland; Steam Deck in Desktop Mode and Game Mode.
- [ ] Per game: backup, restore, quicksave, quickload, auto-backup cycle.
- [ ] Update `docs/windows-smoke-test.md`; add a Linux equivalent.
- [ ] Small beta, then tag 1.0.
