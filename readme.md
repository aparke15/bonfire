# Bonfire

**Soulslike Save Hub.** _You can rest here a while._

Save manager for Souls and Souls-like games, with a command-line tool and a native desktop app.

> **Status:** early prototype. Expect breaking changes to the CLI, the on-disk backup format, and the core API. See [docs/roadmap.md](docs/roadmap.md) for the plan to v1.

**Players:** see the [user guide](docs/user-guide.md) for installing and using the app.

Today the Rust workspace can detect supported Steam games on Linux (including Proton) and Windows, resolve save directories from a manifest, snapshot a game's save files, inspect snapshots, restore through an explicit planning and safety flow, quicksave and quickload for practice, back up automatically when the save changes or the game exits, and prune old automatic snapshots. All adapters (CLI, UI) go through the same core crate so business logic lives in one place.

## Supported Games

All on Steam, on Windows and on Linux through Proton:

| Game | Slug | Steam app ID |
| --- | --- | --- |
| Dark Souls Remastered | `ds1r` | 570940 |
| Dark Souls II | `ds2` | 236430 |
| Dark Souls II: Scholar of the First Sin | `ds2-sotfs` | 335300 |
| Dark Souls III | `ds3` | 374320 |
| Sekiro: Shadows Die Twice | `sekiro` | 814380 |
| Elden Ring (including Seamless Co-op `.co2` saves) | `elden-ring` | 1245620 |
| Armored Core VI: Fires of Rubicon | `ac6` | 1888160 |
| Elden Ring Nightreign (including Seamless Co-op `.co2` saves) | `nightreign` | 2622380 |
| Lies of P | `lies-of-p` | 1627720 |

Save paths, file names, process names and how sure we are of each are in [docs/game-saves.md](docs/game-saves.md). Beta testing on Windows covered Elden Ring, DS2 SotFS, DS3 and Sekiro; the others haven't been tried on a real install yet. Other games can be added, or the built-in entries changed, with a [manifest override file](#game-manifest-override).

## Workspace

- `savecore`: reusable application core and domain logic
- `savectl`: command-line adapter over `savecore`
- `saveui`: minimal `egui/eframe` desktop shell over `savecore`

Important core modules:

- `savecore::api`: application-facing functions for CLI/UI/host adapters; each takes a `savecore::Context`
- `savecore::context`: settings, manifests, Steam install and process provider, resolved once per command
- `savecore::types`: serde-friendly request/response types (the CLI's `--json` output)
- `savecore::snapshot`: the versioned on-disk snapshot format, listing and lookup
- `savecore::config`: settings resolution (flags, environment, config file, platform defaults)
- `savecore::steam`: Steam library and app detection
- `savecore::resolve`: save path expansion and candidate selection
- `savecore::process`: running-game detection (Proton-aware on Linux)
- `savecore::archive`: zip payloads, entry-path validation and checksums
- `savecore::lock`: the backup-root lock that serializes writers
- `savecore::stable`: reading save files the game may be writing (retry until two reads agree)
- `savecore::watch`: the auto-backup service (file watcher plus process watcher, events on a channel)
- `savecore::memory`: reading and writing a running game's memory (`ReadProcessMemory` on Windows, `/proc/<pid>/mem` on Linux)
- `savecore::quitout`: instant quitout, with byte patterns per game, the in-game check and the wait for the title screen (see [ADR 0005](docs/adr/0005-instant-quitout-writes-game-memory.md))
- backup, restore, quick slots and retention are private modules behind `savecore::api`

## Current Commands

Detect installed supported games:

```sh
cargo run -p savectl -- detect
```

Preview a backup plan:

```sh
cargo run -p savectl -- backup elden-ring --dry-run
```

Create a backup in the backup root, optionally labelled:

```sh
cargo run -p savectl -- backup elden-ring
cargo run -p savectl -- backup elden-ring --label "before Margit" --notes "full flasks"
```

Write a complete snapshot somewhere else (restorable by passing that directory):

```sh
cargo run -p savectl -- backup elden-ring --out /tmp/elden-ring-snapshot
```

Provide a Steam ID64 explicitly when needed (always the 17-digit decimal SteamID64; it is converted for games whose save folders spell the account differently):

```sh
cargo run -p savectl -- backup elden-ring --steam-id64 76561198000000000
```

List and inspect snapshots:

```sh
cargo run -p savectl -- list-snapshots
cargo run -p savectl -- show-snapshot ds3/<timestamp>
```

Preview and perform a restore:

```sh
cargo run -p savectl -- plan-restore ds3 ds3/<timestamp>
cargo run -p savectl -- restore ds3 ds3/<timestamp> --dry-run
cargo run -p savectl -- restore ds3 ds3/<timestamp>
```

Restoring is refused while the game is running (see [Practice Workflow](#practice-workflow)); `--allow-running` overrides that for when you are at the title screen:

```sh
cargo run -p savectl -- restore ds3 ds3/<timestamp> --allow-running
```

Quicksave, quickload and choose the quick slot:

```sh
cargo run -p savectl -- quicksave elden-ring
cargo run -p savectl -- quickload elden-ring
cargo run -p savectl -- quick elden-ring               # list quicksaves, * marks the current one
cargo run -p savectl -- quick elden-ring --older       # step back one quicksave (also --newer, --newest)
cargo run -p savectl -- quick elden-ring --select elden-ring/<timestamp>   # quickload any snapshot
```

Quit straight to the title screen, or quit out before a quickload. This works in Dark Souls Remastered, both releases of Dark Souls II, Dark Souls III, Sekiro and Elden Ring. Only a loaded character is quit, and a game running with Easy Anti-Cheat is refused. The [user guide](docs/user-guide.md#instant-quitout) explains what Linux needs.

```sh
cargo run -p savectl -- quitout elden-ring             # reports whether a character was loaded
cargo run -p savectl -- quickload elden-ring --quit-out   # in game: quit out, wait for the save, then load
```

Label a snapshot, or clear its label:

```sh
cargo run -p savectl -- label elden-ring/<timestamp> "Margit, full flasks"
cargo run -p savectl -- label elden-ring/<timestamp>
```

Folders (one level per game) group snapshots; filed snapshots are never pruned:

```sh
cargo run -p savectl -- backup elden-ring --folder Bosses            # created if needed
cargo run -p savectl -- move elden-ring/<timestamp> "Any%"           # omit the folder to unfile
cargo run -p savectl -- list-snapshots elden-ring --folder Bosses    # or --unfiled
cargo run -p savectl -- folder list elden-ring                       # also: create, rename, remove
cargo run -p savectl -- folder rename elden-ring "Any%" Speedruns    # onto an existing name merges
cargo run -p savectl -- folder remove elden-ring Speedruns           # its snapshots become unfiled
```

Locations tag snapshots with an optional place name independent of folders (they don't protect quick, auto or safety snapshots from retention):

```sh
cargo run -p savectl -- backup elden-ring --location "Altus Plateau"
cargo run -p savectl -- location set "Altus Plateau" elden-ring/<timestamp> [more...]
cargo run -p savectl -- location clear elden-ring/<timestamp> [more...]
cargo run -p savectl -- location list elden-ring
cargo run -p savectl -- location rename elden-ring "Altus Plateau" "Altus"   # includes Trash
cargo run -p savectl -- list-snapshots elden-ring --location "Altus Plateau"
```

Move characters between saves (Elden Ring, Sekiro, Dark Souls Remastered, Dark Souls II, Scholar of the First Sin and Dark Souls III; the game must be closed, and the live save is kept as a safety snapshot first):

```sh
cargo run -p savectl -- characters elden-ring                                  # slots of the live save
cargo run -p savectl -- characters elden-ring --snapshot elden-ring/<timestamp>
cargo run -p savectl -- copy-character elden-ring --from-slot 1 --to-slot 3     # duplicate within the save
cargo run -p savectl -- copy-character elden-ring --from-snapshot elden-ring/<timestamp> --from-slot 2 --to-slot 2 --replace
```

A character from another Steam account's save gets the live save's account ID (Dark Souls Remastered's and Dark Souls II's characters record none, so they're copied as they are). Seamless Co-op files: `--file` / `--from-file` / `--to-file ER0000.co2` (`DS30000.co2` in Dark Souls III). For the other games, use `sekiro`, `ds1r`, `ds2`, `ds2-sotfs` or `ds3` instead of `elden-ring`. The format notes are in [`savecore/src/characters/layout.rs`](savecore/src/characters/layout.rs), [`elden_ring.rs`](savecore/src/characters/elden_ring.rs), [`detect/sekiro.rs`](savecore/src/detect/sekiro.rs), [`detect/ds1r.rs`](savecore/src/detect/ds1r.rs), [`detect/ds2.rs`](savecore/src/detect/ds2.rs) and [`detect/ds3.rs`](savecore/src/detect/ds3.rs).

Delete a snapshot to the trash, and get it back (trash older than `[retention] trash_days` is emptied by retention):

```sh
cargo run -p savectl -- delete elden-ring/<timestamp>
cargo run -p savectl -- trash list
cargo run -p savectl -- trash restore elden-ring/<timestamp>
cargo run -p savectl -- trash empty elden-ring          # lists what it would delete
cargo run -p savectl -- trash empty elden-ring --yes    # deletes for good (also --id <snapshot>)
```

Delete old automatic snapshots beyond the retention counts, and expired trash (all games, or one):

```sh
cargo run -p savectl -- prune --dry-run
cargo run -p savectl -- prune elden-ring
```

Auto-backup in the foreground until Ctrl-C (`--json` prints one JSON object per event):

```sh
cargo run -p savectl -- watch elden-ring
cargo run -p savectl -- watch elden-ring --debounce 5
```

Inspect effective config and running-game activity:

```sh
cargo run -p savectl -- show-config
cargo run -p savectl -- check-running ds3
```

Use another config file or backup root for one command (these flags work with every command):

```sh
cargo run -p savectl -- --config ./test-config.toml show-config
cargo run -p savectl -- --backup-root /mnt/backups list-snapshots
```

Emit typed JSON for automation:

```sh
cargo run -p savectl -- --json detect
cargo run -p savectl -- backup ds3 --dry-run --json
```

Run the desktop shell:

```sh
cargo run -p saveui
```

## Configuration

Settings are resolved in this order, highest first: command-line flags, the `soft_souls_steam_root` environment variable (Steam root only), the config file, then platform defaults.

| | Linux | Windows |
| --- | --- | --- |
| Config file | `~/.config/soft-souls/config.toml` | `%APPDATA%\soft-souls\config\config.toml` |
| Backup root | `~/.local/share/soft-souls/backups` | `%LOCALAPPDATA%\soft-souls\data\backups` |

```toml
[paths]
backup_root = "~/souls-backups"          # relative paths resolve against the config file's folder
steam_root_override = "/mnt/games/Steam"
manifests = "my-games.json"              # optional; defaults to games.json next to config.toml

[retention]                              # snapshots kept per game and kind; 0 keeps all
quick = 10                               # defaults shown
auto = 20
safety = 10
trash_days = 30                          # deleted snapshots stay in the trash this long; 0 = until emptied

[steam_ids]                              # which Steam account's save is yours, per game with several
ds3 = "76561198000000000"                # game slug = SteamID64
```

`[steam_ids]` applies to every command and to the app: a backup, restore, quicksave, quickload or watch that names no account (`--steam-id64`) uses the game's entry, and an explicit `--steam-id64` always wins. The app sets it from the account picker in a game's header. Configs from before this setting kept it as `[app].steam_ids`; that is still read while `[steam_ids]` is missing, and moved to `[steam_ids]` the next time the app saves its settings. Loading the config never rewrites the file.

Retention runs after every quicksave (quick), auto-backup (auto) and restore that took a safety snapshot (safety), and on `savectl prune` (all three). The newest snapshots of each kind are kept. Manual snapshots are never pruned, and neither are labeled snapshots, snapshots in a folder, or the current quicksave, whatever its kind or age; those don't count toward the limits either. Pruned snapshots are deleted outright; deleting by hand (`savectl delete`, or **Delete** in the app) goes through the trash.

Snapshot layout in the backup root: `<game>/<timestamp>/` holds `payload.zip` and `metadata.json` (with the snapshot's `label` and `folder`), `<game>/folders.json` lists the game's folders in order, `<game>/quick.json` points at the quickload slot, and `<game>/.trash/<timestamp>/` holds deleted snapshots with a `trashed.json`.

### Game manifest override

To add a game or change a built-in one, put a `games.json` next to `config.toml` (`~/.config/soft-souls/games.json` on Linux, `%APPDATA%\soft-souls\config\games.json` on Windows), or point `paths.manifests` at another file (it must exist). It is a JSON array in the same format as the built-in [`savecore/assets/games.json`](savecore/assets/games.json). An entry with the slug of a built-in game replaces that game entirely; any other slug adds a game.

```json
[
  {
    "name": "Dark Souls III",
    "slug": "ds3",
    "ids": { "steam": 374320, "proc": ["DarkSoulsIII.exe"] },
    "save_locations": {
      "windows": ["%AppData%/DarkSoulsIII/{steamId64Hex}"],
      "linux": ["{steamLibrary}/compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII/{steamId64Hex}"]
    },
    "patterns": ["DS3*.sl2", "DS3*.sl2.bak"]
  }
]
```

Save locations may use `{steamLibrary}` (the game's `steamapps` directory), `{installDir}` (its install folder), one Steam account token (`{steamId64}`, `{steamId64Hex}` or `{steamAccountId}`, see [docs/game-saves.md](docs/game-saves.md#per-account-folders)), `~`, and on Windows `%AppData%`, `%LocalAppData%`, `%UserProfile%`, `%Documents%` or any other environment variable. `patterns` are file-name globs; only matching files are backed up and restored. The file is checked on every start (unique slugs, non-empty patterns, valid globs, known tokens), and an invalid file stops the CLI and the app with an error naming the file and the entry. `savectl show-config` shows which file is used and whether it was found.

## Practice Workflow

FromSoft games read the save file at the title screen and write their in-memory state back once a character is loaded (for Elden Ring, at the "updating save data" toast after pressing a button). So:

1. In game, at the moment you want to come back to (before a boss), quit to the title screen and run `quicksave`, or quicksave while playing (the copy waits until the game has finished writing the file).
2. After dying, quit to the title screen, run `quickload`, then continue.

Quickload works while the game is running; a plain `restore` refuses then, because restoring in game is overwritten by the next save. Restoring at the title screen with `restore --allow-running` does the same as quickload.

Quicksaves are snapshots of kind `quick`; the newest `[retention] quick` of them act as rotating slots. Quickload restores the *current* one: the newest quicksave, unless you picked another with `quick --older`, `--newer` or `--select` (which also accepts manual snapshots to practice from). Each quickload keeps the save it replaces as a `safety` snapshot, unless that save already matches a snapshot (pressing quickload twice adds nothing).

Auto-backup (`savectl watch`, and the desktop app later) takes `auto` snapshots when the save files change (after 3 seconds without further changes) and when the game exits. It skips the snapshot when the files match an existing snapshot of the game, so restores and repeated writes of the same data don't create duplicates.

## Backup Layout

Each snapshot is a directory in the backup root:

```text
<backup root>/<game-slug>/<timestamp>/payload.zip
<backup root>/<game-slug>/<timestamp>/metadata.json
```

Its ID is `<game-slug>/<timestamp>`. Only files matching the game's save patterns are included (for Elden Ring, `ER*.sl2`, `ER*.co2` and their `.bak` files); Steam's `steam_autocloud.vdf` and graphics settings are not. `metadata.json` is versioned (`format_version`) and records the game, creation time, kind (`manual`, `quick`, `auto` or `safety`), optional label and notes, the Steam ID, the source directory, each file's size and SHA-256, the archive's SHA-256 and the app version. For a game whose location Bonfire detects, it also records the main save files' play times per character slot (`play_times`), so the next snapshot can tell which character was played without unzipping this one. Older versions of Bonfire drop them when they rewrite the metadata, and the next snapshot then unzips the save instead. It holds no absolute paths into the backup root, so the root can be moved. It is written last: a directory without it is an incomplete snapshot, listed with a warning and never restored.

The current quicksave is recorded in `<backup root>/<game-slug>/quick.json` as the snapshot's directory name (`{"format_version": 1, "current": "<timestamp>"}`); without it, the newest quicksave is current.

Save files are read until they are stable: each attempt checks size and modification time before and after reading, and the copy is accepted once two attempts 100 ms apart produce identical contents. If the files keep changing for 10 seconds, the backup fails with a message to try again.

Restore always plans first and refuses to write when a blocking warning applies (archive checksum mismatch, ambiguous Steam account, wrong game, game not installed, game running without `--allow-running`). Other warnings don't block: restoring a snapshot taken from another Steam account (the game may refuse a save that belongs to someone else), and restoring into a directory Steam Cloud manages (it has `steam_autocloud.vdf`; Steam may replace the restored save, so restore at the title screen and keep the local files if Steam reports a conflict). It writes the snapshot's save files one at a time over the current ones and leaves every other file in the save directory alone. If the restore would overwrite anything, the current save files are snapshotted first (kind `safety`) unless they already match a snapshot; a failure partway through puts back the files already replaced.

Commands that write (backup, restore, quicksave, quickload, label, prune, each auto-backup) take a lock on the backup root, so the CLI, the desktop app and auto-backup can't interleave writes. Auto-backup holds it only while writing a snapshot, not while waiting.

## Platform Support

Linux support detects common Steam roots, parses `libraryfolders.vdf`, resolves Proton save paths through `{steamLibrary}`, and checks running processes through `/proc`. Under Proton the game's executable link points at Wine's preloader, so running games are matched on `argv[0]` and `comm` as well.

Windows support in `savecore` detects Steam roots from the native registry keys for Valve Steam, falls back to `ProgramFiles(x86)\Steam` and `ProgramFiles\Steam`, reuses the same Steam library/app manifest parsing, expands Windows manifest variables such as `%APPDATA%`, `%LOCALAPPDATA%`, `%USERPROFILE%`, and `%Documents%`, and checks running processes through the Windows API.

Save locations for every [supported game](#supported-games) are in the manifest for both Windows and Proton. Windows support has fixture and cross-target type-check coverage, but still needs real-machine manual validation against actual Steam installs and save directories.

## Desktop App

`saveui` is the practice tool. One process owns a tray icon, global hotkeys and auto-backup; the window can be closed and reopened from the tray without stopping any of them.

- **Games** on the left (marked when running, when they are the hotkey target, and when auto-backup is on). For the selected game: Quicksave, Quickload, stepping the quickload slot (Older / Newer / Newest), "Back up now" with an optional label, a Steam account picker when there are several, and the auto-backup and hotkey-target switches.
- **Snapshots**, filterable by kind (safety snapshots are hidden by default), with local times, labels and the quickload slot marked. Selecting one shows its files and checksum status, lets you relabel it, use it as the quickload slot, or restore it: "Preview restore" shows exactly what will be written and every warning, and Restore only runs that same preview after you tick the confirmation. While the game runs, a normal restore is refused unless you confirm the game is at the title screen.
- **Activity** at the bottom: quicksaves, quickloads, auto-backups and errors from the background, including those triggered by hotkeys while the window was closed.
- **Settings**: backup folder, Steam folder, retention, hotkeys, notifications, close to tray, start in the tray, start on login. They are saved into `config.toml` (the app's own options go in an `[app]` section); comments in the file are kept.

**Hotkeys** default to F5 (quicksave) and F9 (quickload). Instant quitout gets a key only when you set `quitout_key`, and `quickload_quits_out = true` makes quickload quit out first; both are in **Settings → Practice & hotkeys**. Hotkeys act on the supported game that is running; when several are, on the game marked "hotkey target". They are the app's only while a supported game runs and, on Windows, while its window is in front; the rest of the time other programs get the keys. They are registered two ways at once (a press that arrives through both counts once):

- `RegisterHotKey` on Windows, an X11 key grab on Linux. On Wayland desktops this grab goes through XWayland, which still works while a Proton game (an XWayland window) has focus. While a game runs, those keys are taken from other X11 and XWayland windows too.
- On Wayland, also the desktop's GlobalShortcuts portal where it exists (KDE, GNOME, Hyprland). Some desktops ask you to confirm the keys; Hyprland ignores the suggested keys, so bind them in `hyprland.conf` (for example `bind = , F5, global, io.github.aparke15.SoftSoulsSaver:quicksave`). Changing keys in the app applies to the portal after a restart. The portal keeps its keys with no game running; they do nothing then.

After each quicksave or quickload a desktop notification says what happened (turn it off in Settings).

**Tray and window.** On Linux, closing the window keeps the app running only while a tray is available (KDE, waybar's `tray` module, GNOME with the AppIndicator extension); without one, closing quits, and "start in the tray" opens the window anyway. On Windows, closing hides the window to the tray; Windows puts new tray icons in the overflow (^) area, so drag it out to keep it visible. Left-click the icon to show the window; its menu also has Quicksave, Quickload and Quit.

**One instance.** Launching the app again just brings the running one's window forward. On Windows, launching it as administrator replaces a running one that isn't: hotkeys can't reach the app from a game that runs as administrator unless the app does too. **Start on login** adds an XDG autostart entry on Linux or a `Run` registry value on Windows, starting in the tray.

For Linux desktop integration, install [`packaging/linux/io.github.aparke15.SoftSoulsSaver.desktop`](packaging/linux/io.github.aparke15.SoftSoulsSaver.desktop) into `~/.local/share/applications/` (adjust `Exec` if `saveui` isn't on your `PATH`); the file name matches the app's Wayland app ID.

The app calls `savecore::api` directly and never shells out to `savectl`.

## Development

Format, lint, and test:

```sh
cargo fmt
cargo clippy
cargo test
```

Linux support remains the most exercised path. Windows core support exists but has not yet been validated on a real machine.

## CI and Releases

Every push to `main` and every pull request runs `.github/workflows/ci.yml`: rustfmt, then clippy with warnings denied and the test suite on Linux and Windows.

To cut a release, open **Actions > Tag and release > Run workflow** on GitHub, leave the branch on `main` and choose the version bump:

- **default** picks one of the next three from the `[Unreleased]` notes in `CHANGELOG.md`: patch if there are only `Fixed` or `Security` notes, major if there is a `Removed` section or a note says `BREAKING` (minor before 1.0), and minor otherwise.
- **major**, **minor** and **patch** give the next beta. If the current beta already covers the bump, only its number goes up: from `0.1.0-beta.6`, minor and patch both give `0.1.0-beta.7`, and major gives `1.0.0-beta.1`. From `0.1.0`, patch gives `0.1.1-beta.1`.
- **manual** uses the version you enter.

**Beta release** is checked by default. Uncheck it for a full release: the version then has no `-beta.N` (from `0.1.0-beta.6`, minor and patch give `0.1.0`, and major gives `1.0.0`), and the release isn't marked as a pre-release.

`.github/workflows/tag-and-release.yml` then:

1. Runs the same tests as CI.
2. Builds with that version set in the root `Cargo.toml` (`[workspace.package] version`, shared by every crate) and `Cargo.lock`, and the `[Unreleased]` notes in `CHANGELOG.md` moved under it.
3. Pushes that commit and its tag to `main`, and publishes the release.

If a test or build fails, nothing is pushed. If something else is merged to `main` while it runs, the push is refused; start a new run.

To release without that workflow, make those changes yourself, commit, then tag and push: `git tag v0.1.0 && git push origin v0.1.0`.

Either way, `.github/workflows/release.yml` checks that the tag is `v` plus that version, builds `savectl` and `saveui` in release mode, and publishes a GitHub Release (tags with a `-`, like `v1.0.0-beta.1`, are marked as pre-releases) with:

- `bonfire-<tag>-x86_64-unknown-linux-gnu.tar.gz`: both programs, `install.sh` (per-user install with an app-menu entry and icon), the user guide, readme, changelog and licenses.
- `bonfire-<tag>-x86_64-pc-windows-msvc.zip`: both programs (with the app icon embedded), the same documents.
- A `.sha256` per archive and a combined `SHA256SUMS`.

The Windows builds are not code-signed; the user guide explains the SmartScreen prompt.

The app icon is the Sunlight emblem from Dark Souls, in `saveui/assets/icon/icon.svg`; `scripts/render-icon.sh` (needs `rsvg-convert` and ImageMagick) renders the committed PNG and ICO files from it.

## Windows Manual Testing

Build Windows release binaries from Linux with the GNU Windows target:

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu -p savectl -p saveui
```

Game metadata is embedded into the binaries, so `savectl.exe` and `saveui.exe` can be copied to a Windows machine on their own. There is no packaging script in the repo yet; `dist/` is git-ignored for locally assembled bundles.

See `docs/windows-smoke-test.md` for the manual checklist to run on a real Windows Steam machine.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

The app icon is the exception: it is the Sunlight emblem from Dark Souls, © FromSoftware / Bandai Namco Entertainment, and isn't covered by these licenses. This is an unofficial fan project, not affiliated with or endorsed by either company.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
