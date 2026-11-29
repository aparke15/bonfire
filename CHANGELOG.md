# Changelog

All notable changes to Soft Souls Saver are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). Every crate in the workspace shares one version, set in the root `Cargo.toml` (`[workspace.package] version`); release tags are `v<version>`.

## [Unreleased]

## [0.1.0-beta.1] - 2026-11-29

First public release (beta). Everything below is new.

### Games
- Dark Souls Remastered, Dark Souls II: Scholar of the First Sin, Dark Souls III, Sekiro, Elden Ring (including Seamless Co-op saves), Armored Core VI, Elden Ring Nightreign and Lies of P, on Windows and on Linux through Proton. Save folders are found in every Steam library, including each game's per-account folder naming (decimal or hex SteamID64, or the 32-bit account ID). See [docs/game-saves.md](docs/game-saves.md).
- A `games.json` next to `config.toml` adds games or replaces built-in ones.

### Backups and restore
- Snapshots of a game's save files (only the files matching its save patterns), with labels, notes and kinds: manual, quick, auto and safety.
- Restores write only the snapshot's save files, one at a time, leave everything else in the save folder alone (including Steam's `steam_autocloud.vdf`), roll back on failure, and keep the save they replace as a safety snapshot.
- Restore previews with warnings: wrong game, archive checksum mismatch, ambiguous Steam account, snapshot from another account, Steam Cloud managing the folder, game running.
- Save files are copied only once two reads agree, so a backup taken while the game is writing never comes out torn.
- Retention per kind (defaults: 10 quick, 20 auto, 10 safety per game); manual snapshots are never removed.

### Practice tool
- Quicksave and quickload, with a quickload slot you can step back through or point at any snapshot.
- Quickload works while the game sits at the title screen; normal restores are refused while the game runs.
- Auto-backup when the save changes and when the game exits.

### Desktop app
- Tray icon, global hotkeys (F5 / F9 by default; X11 / XWayland and the Wayland shortcut portal on Linux), desktop notifications, auto-backup, single instance, start in the tray, start on login.
- Snapshot browser with filters, labels, restore preview and confirmation; settings editor that keeps comments in `config.toml`.

### Command line
- `savectl`: `detect`, `backup`, `plan-restore`, `restore`, `list-snapshots`, `show-snapshot`, `label`, `quicksave`, `quickload`, `quick`, `watch`, `prune`, `show-config`, `check-running`, all with `--json`.

### Packaging
- Linux tarball with a per-user `install.sh`, desktop entry and icons; Windows zip; SHA-256 checksums.
