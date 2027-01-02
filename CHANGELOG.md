# Changelog

All notable changes to Bonfire are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). Every crate in the workspace shares one version, set in the root `Cargo.toml` (`[workspace.package] version`); release tags are `v<version>`.

## [Unreleased]

### Added
- On Windows, Bonfire shows what happened over the game after each quicksave, quickload and quitout. A quicksave and a quickload put a band across the middle of the screen for a moment, reading **You saved** or **You loaded**. A quitout shows a small notice in the top right corner, *Quit out*, and so does anything that failed, with the reason. Until now the only feedback in a fullscreen game was a sound, because Windows holds notifications back there. Neither takes the focus or a click from the game, and both go away by themselves. They can't show over a game in exclusive fullscreen; borderless and windowed work. **Settings → Notifications → Show what happened over the game** turns them off (`overlay` under `[app]`).

### Changed
- Quicksave, quickload and quitout each play their own sound, and a failure a fourth, so in a fullscreen game you can hear which one happened: two notes up for a quicksave, three down for a quickload, one sliding down for a quitout, and the same low note twice when something failed. They used to share the system's default beep. The sounds are Bonfire's own and no longer depend on the Windows sound scheme or the Linux sound theme. On Linux they play through `paplay`, `pw-play`, `canberra-gtk-play` or `aplay`, whichever is there.
- Hotkeys no longer take their keys from other programs when no supported game is running: **F5** refreshes a browser page again, and Bonfire does nothing when it's pressed. On Windows the keys are Bonfire's only while a game's window is in front, and go back to other programs as soon as you switch away. A game that starts gets its hotkeys at the next check of running games, up to 10 seconds from the tray. The tray menu and the **Quicksave** and **Quickload** buttons work as before, with or without a game running. Under a Wayland desktop's own shortcut service (KDE, GNOME, Hyprland), which can't hand keys back, the keys stay taken and only do nothing. The status bar's hotkey pill shows **waiting for a game** when none is running, and **Hotkey target** now says what it does: it picks the game when several are running, and the tray menu's game when none is.

### Fixed
- Hotkeys work in the Steam Deck's Game Mode, and in any game run under gamescope. gamescope gives a game an X server of its own, and Bonfire only listened on the desktop's. It now finds the running game's server and takes the keys there as well, for as long as the game runs. The user guide says how to put the keys on the Deck's back buttons; it used to say Game Mode blocks hotkeys, which was wrong.
- Names, labels, folders, locations and paths in Japanese, Chinese, Korean, Thai and other scripts no longer show as empty boxes, in the window and in the notice over the game. Bonfire's own fonts cover Latin, Greek and Cyrillic; for anything else it now uses a font installed on the system, found the first time such text is shown. Emoji show in colour. Bonfire's own text looks as it did. Text still shows as boxes where no installed font has it, which on Linux usually means installing a font such as Noto Sans CJK.
- Symbols in the window no longer show as empty boxes: the close buttons of **Settings**, toasts and the filter, the arrow on the **Activity** button and the unread warnings count in the status bar. The hotkey pill reads `F5 · F9 for Elden Ring` and the empty Trash names **the Trash section of Settings**, where both had an arrow that showed as a box.
- On Linux, the app starts on distributions with glibc 2.39 or newer, such as Ubuntu 24.04 and SteamOS 3.7 and 3.8 on the Steam Deck. Recent betas needed glibc 2.43 and stopped with a `GLIBC_2.43 not found` error there. `savectl` wasn't affected.

## [0.1.0-beta.6] - 2026-12-28

Fixes for saves, character copies, hotkeys, auto-backup, settings and the Linux tray, plus hotkeys on the numpad.

### Changed
- The desktop app uses less CPU in the tray: with its window closed it checks which games are running every 10 seconds instead of every 2. Hotkeys and quick actions still check at the moment you use them, and auto-backup checks as before. The warning that a game started as administrator hides hotkeys can come up to 10 seconds after it starts.

### Fixed
- Pressing a key that is already a hotkey while **Settings → Practice & hotkeys** waits for a new one records it. Pressing **F9** there to swap the keys quickloaded instead, replacing the live save. Hotkeys now rest until the key is chosen and let go.
- With **Quickload quits out first** on, quickload pressed right after the quitout key waits for the save the game writes on the way out. It loaded at once, and the game's save then replaced the checkpoint. When no character is loaded, the message now says what to do if the game was on a loading screen, which Bonfire can't tell from the title screen: the game carries on there and overwrites the loaded save. In `--json` output, `quickload` has a `maybe_loading` field.
- On KDE, GNOME and Hyprland under Wayland, turning hotkeys off or clearing the quitout key takes effect at once. The desktop's shortcuts kept working until Bonfire was restarted.
- A restore, quickload or character copy never deletes the safety snapshot it has just taken. With the clock behind the safety snapshots already kept (after a dead CMOS battery, for example), retention took the new one for the oldest and removed it, so the replaced save was lost. Retention also spares the snapshot being restored or copied from, so it is still there if writing the save fails.
- Restoring before the game has made its save folder, as on a new PC, goes to the snapshot's own Steam account. It used to write into a folder literally named `{steamId64Hex}` and report success. If the snapshot has no account recorded, the restore is refused.
- With two Steam accounts' saves and none picked, the game's header, **Open save folder** and **Copy save path** use the folder that backups read.
- The Characters tab and `savectl characters` read and write the game's own save file when copies of it, such as `ER0000 - Copy.sl2`, are in the same folder. They used to pick the copy.
- A snapshot of a save that hasn't changed since the last snapshot gets the same location. It used to get the most-played character's.
- Numpad keys can be hotkeys, together with **Ctrl** or **Alt**. Recording one bound the main row's key instead, so the numpad key did nothing and the main row's stopped working in other programs. On Linux, where the two look the same to Bonfire, record the key and click **Use numpad**.
- Copying a character with both `ER0000.sl2` and Seamless Co-op's `ER0000.co2` in the live save (or Dark Souls III's pair) can no longer overwrite a character you didn't pick. **Into your save** listed the slots of the `.sl2` while the copy went to the `.co2`. It now always lists the file the copy writes to, and changing the file clears **Replace**. When the live save has no such file, **Copy character** is disabled instead of failing.
- A power loss just after a write can no longer leave a snapshot's `metadata.json`, `config.toml` or the quick slot empty. Bonfire now flushes these files to disk before they replace the old ones, as it already did for archives and restored saves.
- A mistake in `config.toml` or `games.json` no longer turns auto-backup off or resets the app's own settings. One value Bonfire couldn't use, such as `quick = "ten"` under `[retention]`, brought back the default hotkeys, theme and other `[app]` settings until it was fixed, and auto-backup stayed off even after that. The app now keeps its settings and running auto-backups, and **Refresh** after fixing the file starts what couldn't start.
- **Start on login** starts the version of Bonfire you last ran. After an update to a new folder it kept starting the old version, which then also opened in place of the new one, or nothing if the old folder was gone.
- Changing the retention counts, the backup folder or a game's Steam account now reaches auto-backup at once. An auto-backup that was already running kept the settings it started with, so it could delete auto snapshots the new count keeps, write to the old folder, or never back up the account you picked.
- Enter and Space do one thing at a time in the game view. Pressed on a button reached with Tab, they also made the selected snapshot the quick slot or closed its details, so **Quickload** could load a snapshot the card didn't show. Enter after typing in the filter or a snapshot's label made the selected snapshot the quick slot too. They now act on the table only when no button or text field has the keyboard.
- Esc in a snapshot's label only cancels the rename, and Esc in the filter only clears it. Both also closed the details panel, which took the first Esc from the filter.
- Renaming a snapshot with F2 always starts from its label. With the details panel closed and the snapshot's row filtered out, the field opened empty and clicking away erased the label.
- Deleting, moving or restoring several snapshots at once keeps the window right when one of them fails, because a file in its folder is open, for example. The ones already done stayed in the table as they were, without an Undo, and trying again failed on them. The table now shows them where they went, with an Undo for just those, and the error for the rest.
- On Linux, closing the window keeps Bonfire running in a tray that was already there when it started. Bonfire only noticed a tray that appeared later, so on KDE, for example, closing the window quit it, and starting in the tray opened a window. Starting in the tray also works with **Closing keeps the app running in the tray** turned off.
- Renaming a snapshot in the details panel can be undone, as renaming in the table already could.
- **Show** in Settings and **Show log file** work when the path has a space in it.
- On Linux, Bonfire reports an error when it can't read `/proc`, where it looks for running games. It assumed no game was running and let a restore go ahead.

## [0.1.0-beta.5] - 2026-12-22

Faster snapshots, quicksaves, restores and quickloads, a faster Characters tab and startup, and a smoother snapshot table with many snapshots.

### Changed
- Taking a snapshot (a quicksave, backup, auto-backup or the safety snapshot before a restore) reads the save files faster and with half the memory. Bonfire still reads them twice, 100 ms apart, to be sure the game isn't writing them, but the second read now compares as it goes instead of keeping a second copy, and the first is hashed during the pause. For Elden Ring's two 29 MB files, reading takes about 140 ms instead of 170 ms and uses about 60 MB instead of 115 MB.
- The desktop app starts with less work: it reads settings and looks for Steam games once at startup instead of three times. Finding Steam games reads only the Steam manifests of the games Bonfire supports, including ones added in `games.json`, instead of every installed game's, so a Steam library with hundreds of other games no longer slows it down, and an unreadable manifest of another game no longer stops Bonfire from finding its own.
- Snapshots of Dark Souls Remastered, Dark Souls II, Scholar of the First Sin, Dark Souls III and Nightreign are written about ten times faster: about 35 ms instead of 400 ms for Dark Souls III's save and its `.bak`, and 70 ms instead of 800 ms for Nightreign's. These saves are encrypted, so compressing them never made `payload.zip` smaller; Bonfire now stores them uncompressed. Elden Ring snapshots are written in about 170 ms instead of 240 ms, for an archive about 2% bigger. This speeds up quicksaves, backups and the safety snapshot taken before a restore or quickload. Existing snapshots restore as before.
- The Characters tab opens faster on the live save: it reads the save once for both sides instead of twice, and reads only the character file it lists, once that file has stopped changing, instead of every save file. On an Elden Ring save of about 28 MB with its `.bak` and a `.co2`, it takes about 170 ms instead of 280 to 370 ms. A save file the game is still writing, such as its `.bak`, no longer holds up the list. `savectl characters` reads the live save the same way. Copying a character still reads the whole save, to keep it as a safety snapshot first.
- Checking whether a game is running takes less CPU on Windows: Bonfire reads each process's full path once instead of on every check, taking about 20 ms instead of 32 ms with 380 processes running. The desktop app checks every 2 seconds, and once more for each game with auto-backup on.
- The desktop app scrolls and hovers more smoothly with many snapshots: it filters and sorts the snapshot table and counts the navigator's locations only when the snapshots, the filters or the sort change, instead of on every frame. With 500 snapshots, the snapshot list and navigator take about 0.1 ms a frame instead of 0.6 to 2 ms, and about 0.3 ms instead of 2.7 to 5.4 ms with every snapshot selected.
- Restores and quickloads do less work. They check which programs are running once instead of twice, and a quickload that quits out first checks twice instead of four times (once when there was nothing to quit out of). Before replacing a save file, Bonfire keeps the old one as a hard link instead of copying it in full, so it can still put it back if a later file fails; a save the game holds open, and a file system without hard links, still get a copy. For Elden Ring's two 29 MB files on Windows, a quickload takes about 425 ms instead of 445 ms and a restore about 405 ms instead of 445 ms.
- Taking a snapshot reads the game's other snapshots at most once, instead of up to four times, and detecting its location no longer unzips a save file that hasn't changed since the previous snapshot. With 300 snapshots of an Elden Ring save, a quicksave takes about 370 ms instead of 415 ms, or 315 ms instead of 415 ms when the save hasn't changed, an auto-backup or the safety snapshot before a restore or quickload about 375 ms instead of 450 ms, and a quicksave with a Seamless Co-op save about 510 ms instead of 590 ms. The more snapshots a game has, the more this saves. Renaming or removing a folder also reads the snapshots once instead of twice.
- Detecting a new snapshot's location after you've played no longer unzips the previous snapshot's save. Each snapshot now records the play time of every character slot of its main save files, the same ten numbers per file that detection compares, in a new optional `play_times` field of `metadata.json`, and the next snapshot compares with those. Snapshots with a location you typed record them too. `format_version` stays 1. With 300 snapshots of an Elden Ring save, a quicksave or auto-backup after playing, the safety snapshot before a restore or quickload, and a quicksave with a Seamless Co-op save are each about 50 ms faster: a quicksave after playing takes about as long as one with a location you typed. Recording the play times takes under 1 ms. Detected locations are the same as before. Existing snapshots aren't changed, so the first snapshot after updating still unzips the previous one's save. Older versions of Bonfire read the new field without trouble, but drop it when they rewrite a snapshot's metadata (when you change its label, folder or location, or quickload it); the next snapshot then unzips that snapshot's save, as before.

## [0.1.0-beta.4] - 2026-12-19

Instant quitout, detected locations and moving characters for Sekiro and the Dark Souls games, and Elden Ring locations that cover the whole map and name the last rested Site of Grace.

### Added
- Instant quitout: a hotkey sends the game straight to the title screen. Bonfire sets the game's own quit request in its memory, and only while a character is loaded. It works in Dark Souls Remastered, Dark Souls II, Scholar of the First Sin, Dark Souls III, Sekiro and Elden Ring, on Windows and on Linux through Proton. The key is set under **Settings → Practice & hotkeys** and is unbound by default. A game running with Easy Anti-Cheat is refused. On Linux, where `kernel.yama.ptrace_scope` usually refuses access, the error says how to allow it.
- **Quickload quits out first** (off by default): in game, quickload quits to the title screen, waits until the game has finished writing its save, then loads. If the quitout fails, nothing is loaded.
- `savectl quitout <game>` and `savectl quickload <game> --quit-out`. In `--json` output, `quickload` has a `quit_out` field.
- Detected locations for Sekiro: a new snapshot gets the area the character you're playing is in, such as "Ashina Outskirts" or "Senpou Temple, Mt. Kongo", named with the game's own text. The character is the one whose play time changed since the previous snapshot, as in Elden Ring. A location you type always wins.
- Detected locations for Dark Souls III: a new snapshot gets the area the character you're playing is in, such as "Firelink Shrine" or "The Ringed City", named with the game's own text, including both DLCs. The character is chosen as in Elden Ring and Sekiro, and a Seamless Co-op save is read when it's the one that changed. A location you type always wins.
- Detected locations for Dark Souls Remastered: a new snapshot gets the area the character you're playing is in, such as "Firelink Shrine" or "Darkroot Basin", named with the game's own text. A location you type always wins.
- Detected locations for Dark Souls II and Scholar of the First Sin: a new snapshot gets the area the character you're playing is in, such as "Majula" or "Aldia's Keep", named with the game's own text. A location you type always wins.
- Game manifests have a `locations` key that turns on detected locations, separately from `characters`, which turns on moving characters.
- Moving characters for Sekiro: the **Characters** tab, a snapshot's **Copy a character from this…**, and `savectl characters sekiro` / `copy-character sekiro` copy a character from the live save or any snapshot into a slot of the live save, as for Elden Ring. A character from another Steam account's save gets the live save's account ID. Sekiro's characters have no names or levels, so they're listed by place and play time. Only `S0000.sl2` is changed, not the game's `.bak`.
- Moving characters for Dark Souls Remastered, in the same places (`savectl characters ds1r`). Characters are listed by name and level. The save doesn't record the Steam account, so a character from another account's save is copied as it is. Only `DRAKS0005.sl2` is changed.
- Moving characters for Dark Souls III, in the same places (`savectl characters ds3`), including Seamless Co-op's `DS30000.co2`. Characters are listed by name and level. A character from another Steam account's save gets the live save's account ID: its slot is decrypted, the ID replaced, and the slot encrypted again.
- Moving characters for Dark Souls II and Scholar of the First Sin, in the same places (`savectl characters ds2` or `ds2-sotfs`). Characters are listed by name and level. A slot is two entries in the save, and both are copied. The characters don't record the Steam account, so one from another account's save is copied as it is. Only `DARKSII0000.sl2` or `DS2SOFS0000.sl2` is changed.

### Changed
- `savectl characters --json` gives `steam_id64` as `null` for Dark Souls Remastered's and Dark Souls II's saves, whose characters don't record the account, and the plain output leaves the account out.
- Moving characters refuses a save whose menu block (the load menu's summaries) fails its checksum, whether copying from it or into it: the game rejects such a save, and copying into it would have given it a matching checksum. Listing its characters says it's damaged.
- The Characters tab lists Elden Ring characters as "Name, level 120", as `savectl characters` does.
- Detected locations count a character created since the last snapshot as the one played, so a new character gets its starting area. When more than one character changed, as after restoring an older save, there's no location rather than a guess. The last snapshot compared with is now the latest one of the same Steam account, skipping other accounts' snapshots.
- The desktop app shows a game's snapshots faster: it reads them once instead of four times, taking about 70 ms instead of 540 ms for 500 snapshots. Elden Ring quicksaves and quickloads are about 40 ms faster, because location detection checks only the played character's slot.
- Detected Elden Ring locations now include the Site of Grace where the character last rested, such as "Limgrave — Agheel Lake North" or "Roundtable Hold — Table of Lost Grace". A grace with the same name as its place is shown once. When the grace can't be read, or isn't one of the game's, the location is the place alone. When the place is unknown but the grace is known, the location is the grace alone, since grace names come from the game's own data. Existing snapshots keep their locations.
- Detected Elden Ring locations now cover the whole map: every open-world region of the base game and the DLC (such as Altus Plateau, Caelid and Gravesite Plain), the legacy dungeons, the underground, the DLC's areas, and the catacombs, caves, tunnels, gaols and divine towers. Bonfire's place table is now generated from the game's own text, so place names match the game: Specimen Storehouse and Flame Peak no longer add their region in parentheses.

## [0.1.0-beta.3] - 2026-12-13

A redesigned desktop app: a navigator, a sortable snapshot table with a details panel and snapshot menus, a checkpoint card with attempt counts, toasts with Undo, and snapshot locations, which Elden Ring snapshots now detect.

### Added
- Empty views offer next steps for game detection, missing save folders, first quicksaves, empty snapshot folders, filters and Trash.
- The game header's **⋯** menu opens the game's save or backup folder, copies the save path and lets you choose a Steam account.
- Attempt counts on snapshots: each successful quickload increments `attempts` in the restored snapshot's metadata (surviving restarts, switching the quick slot, and Trash round trips), with a core operation to set or reset the count and display in `savectl` (`quickload`, `show-snapshot`, `list-snapshots`, `quick`).
- Attempt counts in the desktop app: the checkpoint card shows `attempt n` for the quick slot (hidden at 0, with a **Show attempt count** switch under **Settings → Practice & hotkeys**), the details panel shows **Attempts** when above 0, the snapshot table has a sortable **Attempts** column (hidden on narrow windows after Size), and the snapshot menu has **Reset attempts** with an 8-second **Undo** toast.
- Sort the snapshot table by clicking any column header (Label, Kind, Folder, When or Size); click again to reverse. Labels sort in natural order ("Attempt 2" before "Attempt 10") with unlabelled snapshots last, folders follow your folder order with Unfiled last, kinds follow manual → quick → auto → safety → incomplete, and ties break on newest first then snapshot ID. Each game's sort order is saved independently in `config.toml` under `[app.snapshot_sort]`, and selection and scroll position follow the selected snapshot through a re-sort.
- A filter field (**Ctrl+F**) above the snapshot table that matches label, folder, kind and date, with **Esc** or the **Showing N of M · Clear filter** footer to clear it while keeping navigator counts unfiltered.
- Bottom-right toasts with an 8-second **Undo** (or **Ctrl+Z** while the toast is visible) for **Delete**, **Move** and **Rename**. Deleting the quick slot names what quickload now restores (or says no quick slot is left), and **Undo** restores the snapshot from the Trash and makes it the quick slot again. Error toasts stay until dismissed.
- Snapshot locations (core and CLI): attach an optional free-text place name (such as "Altus Plateau") to snapshots independent of folders, with `savectl backup --location`, `savectl location set` / `clear` / `list` / `rename` (renaming across live snapshots and Trash), and `savectl list-snapshots --location`. Locations are trimmed, grouped ignoring letter case (keeping the first spelling seen), and do not protect automatic snapshots from retention.
- Snapshot locations in the desktop app: **Set location…** in the snapshot menu (**L**) and the details panel opens a dialog with suggestions from the game's locations (empty clears it; a multi-selection sets them all; it notes that locations don't protect quick, auto and safety snapshots from retention). The snapshot table has a sortable **Location** column that the filter also searches, and the navigator lists each location in use with its count under **Locations**. Selecting one shows its snapshots across folders; right-click → **Rename…** renames (or merges) it across the game. Setting and renaming show an 8-second **Undo** toast.
- Detected locations for Elden Ring: a new snapshot gets the place the character being played is in (such as "Stormveil Castle" or "Limgrave"), read from the main `ER0000.sl2` (or `.co2`) and named with Bonfire's own place table. The character is the one whose play time changed since the game's previous snapshot, or the most played one. The metadata records `location_source = "detected"`; a location you type always wins, and setting or renaming one makes it yours. Unknown places and modded saves get no location.
- Steam library hero art behind the checkpoint card, using only images your Steam client has already cached on disk (including custom grid heroes) under a theme-matched scrim. Toggle **Show game art** under **Settings → Appearance** (on by default).
- A menu for each snapshot: right-click it, click its **⋯**, or press Shift+F10 / the Menu key on the selected one. It has **Make quick slot**, **Restore…**, **Rename**, **Move to** (including **New folder…**, which creates a folder and moves the snapshot into it), **Copy a character from this…** for games with Characters, **Copy snapshot ID**, **Show in file manager** and **Delete**. Incomplete snapshots offer only Copy snapshot ID, Show in file manager and Delete, and items that change something wait while another change is running.
- Rename a snapshot right in its row: press **F2**, double-click its label or choose **Rename** in its menu. **Enter** or clicking elsewhere saves, **Esc** cancels and an empty label clears it.
- Select several snapshots with Ctrl-click, Shift-click or **Ctrl+A**, then **Move to**, **Copy snapshot IDs** or **Delete** them together, with one **Undo**.
- Keyboard shortcuts for the snapshot list: arrows, Home, End, Page Up and Page Down move the selection (Shift extends it), **Enter** makes the quick slot, **Ctrl+R** restores, **F2** renames, **M** opens **Move to**, **Del** deletes, **Space** shows or hides the details, and **Esc** closes the details, then clears the selection, then the filter. **Alt+←/→** steps the quick slot to the older or newer quicksave and **Ctrl+1…9** switches game. The configured quicksave and quickload keys are never taken.

### Changed
- The game header shows when the game is running and has toggle chips for **Auto-backup** and **Hotkey target**. The save path shares a line with the Steam account picker when it is shown.
- Moved the four kind checkboxes into a **Kinds ▾** popover (with Safety off by default and a short explanation of safety snapshots) and saved the selection in `config.toml` across launches. Incomplete snapshots always remain visible.
- **+ Back up** in the snapshot toolbar creates a manual snapshot in the folder you're viewing. Use its arrow or **Ctrl+B** to set a label, choose a folder, or add an in-game location. If the view hides the new snapshot, choose **Show snapshot** in the toast.
- The left navigator replaces the top bar and folder toolbar. It shows one row per game with status icons, plus the selected game's folders, snapshot counts and Trash. Right-click a folder to rename or remove it. Refresh and Settings are in the navigator footer.
- The quick slot marker now suggests the game's rest point: a flame on a coiled stem for the Dark Souls games, a point of light for Elden Ring and Nightreign, a carved idol for Sekiro, a lantern for Lies of P and a diamond for Armored Core VI. The details panel shows it on the quick slot too.
- Create folders with the folder-plus button or Ctrl+Shift+N. Folder dialogs show when a name already exists and ask you to confirm before merging or removing a folder.
- Selecting a snapshot opens a details panel on the right (floating over the list in a narrow window) with its label, which you rename in place, kind, time, folder, Steam account, notes, warnings, checksum and files, plus **Make quick slot**, **Restore…** and a **⋯** menu. **Esc** or its **✕** closes it. The folder picker, **Use for quickload** and **Delete** buttons are gone from the details; they're in the snapshot menu.
- Restoring happens in a **Restore** dialog with the same plan, warnings, title-screen checkbox and confirmation as the old inline preview. **Enter** never confirms it, and changing the Steam account closes it.
- Snapshots are listed in a table with Label, Kind, Folder, When and Size columns, grouped under Today, Yesterday and earlier days. Today's times read "5 min ago"; hover for the exact time. A flame and an accent bar mark the quick slot instead of "(quickload)", and clicking the space beside any other snapshot makes it the quick slot. Unlabelled snapshots are titled by kind and time, like "Quicksave · 09:21". Incomplete snapshots show a warning sign.
- Replaced the practice row with a checkpoint card showing what **Quickload** restores, an **Older** / **Newer** / **Newest** stepper with your position in the quicksaves, **Quicksave** and **Quickload** buttons with keycaps when hotkeys route to the game, a dismissible title-screen hint while the game runs, and a glowing border that flashes when a quicksave or quickload lands. Clicking the checkpoint headline selects and scrolls to that snapshot in the list.
- A compact status bar shows which game the hotkeys will act on, the latest result and unread warnings. Open the resizable **Activity** drawer with Ctrl+` to filter and copy the log. The first error opens the drawer, and error toasts stay visible until dismissed.
- Reorganised **Settings** into sections (Appearance, Practice & hotkeys, Backups & retention, Trash, Notifications, Window & tray, Locations on disk) with a sticky **Unsaved changes · Revert · Save** bar when edited, **Esc** to close (prompting when unsaved), press-a-key hotkey recorders that warn when both keys match, and an About line carrying the app subtitle and tagline.
- **Trash** now uses the shared snapshot table with **Label**, **Kind**, **Deleted**, **Expires** and **Size** columns and its own unsaved session sort (newest deleted first). Right-click a row or click its **⋯** for **Restore from Trash** and **Delete for good…**, and use **Empty trash…** in the toolbar whenever the Trash is non-empty. Permanent deletes open confirmation dialogs that keep the explicit checkbox and never confirm on **Enter**, and a snapshot that was the quick slot when deleted in the current session shows a dimmed quick-slot marker.

### Fixed
- Clicking a snapshot no longer hashes its whole archive. The checksum is checked when the details panel shows it and before a restore, one at a time, so moving quickly through the list doesn't queue a check per row.
- A backup taken just as the game was rewriting its save could capture an empty file. Bonfire now waits for the save to be written.
- A damaged quick slot file hid the game's snapshots, folders and trash. You can now pick a snapshot with **Make quick slot** or choose **Newest** to repair the quick slot.

## [0.1.0-beta.2] - 2026-12-11

The app is now called Bonfire. Character transfer, themes, folders and a trash, plus fixes from beta testing on Windows.

### Added
- Themes: 13 dark and 13 light ones, or **System**, which follows the desktop's light or dark mode. Pick one in **Settings**; it applies and is saved right away.
- A theme builder: **New theme** in **Settings** makes a theme from a background, a text and an accent color. Hard-to-read combinations are refused.
- Moving characters (Elden Ring): copy a character from the live save or any snapshot into a slot of the live save, including between Steam accounts (the copy gets the live save's SteamID) and Seamless Co-op `.co2` files. Refused while the game runs; the live save is kept as a safety snapshot first. `savectl characters` / `copy-character`, and a Characters tab in the app.
- Folders: one level of folders per game to organize snapshots (`savectl folder`, `move`, `backup --folder`, `list-snapshots --folder`; a folder bar in the app). Filing a snapshot never moves its files.
- Trash: deleting a snapshot (`savectl delete`, **Delete** in the app) moves it to the game's trash, from which it can be restored. Trash older than `[retention] trash_days` (default 30; 0 keeps it) is emptied automatically; `savectl trash empty --yes` or the app's **Empty trash** does it now.
- Dark Souls II (the original release, `ds2`). It shares its save folder and executable name with Scholar of the First Sin; save file patterns and the install folder keep them apart.
- A sound after each quicksave and quickload (setting: `sounds`), since Windows holds notifications back during fullscreen games.
- The activity log is saved to `saveui.log` in the data folder, can be selected and copied, and has **Copy** and **Show log file** buttons.
- Running games are marked in the game list (a green name and a RUNNING tag), checked every 2 seconds instead of only on Refresh.
- A warning when a game runs as administrator and the app doesn't (Windows), since Windows then hides the game's key presses from the app: **hotkeys blocked** in the game list, a notification and a line in the activity log.

### Changed
- Launching the app as administrator now replaces a running copy that isn't administrator (Windows). It used to bring the old one's window forward and exit.
- On Linux the app now follows a desktop set to light mode. It was always dark before; pick a dark theme in **Settings** to keep that.
- Warnings, errors and the running game's name have more contrast, in light mode above all.
- The Steam account picked per game is core config (`[steam_ids]` in `config.toml`), so `savectl` uses it too when no `--steam-id64` is given. An older `[app].steam_ids` is still read, and moved to `[steam_ids]` when the app next saves its settings.
- Retention no longer removes labeled snapshots or snapshots in a folder, and doesn't count them toward the limits.
- Safety snapshots record "before restoring …" in their notes instead of their label, so they still rotate.
- The app is now called Bonfire (it was Soft Souls Saver). Backups and settings stay in the same `soft-souls` folders, and the programs are still `saveui` and `savectl`. Release archives are named `bonfire-…`.
- A new app icon: the Sunlight emblem from Dark Souls.

### Fixed
- One hotkey press could quicksave or quickload twice, when the first took longer than 0.4 seconds.
- Hotkeys didn't fire while Dark Souls III or Sekiro had focus on Windows. A low-level keyboard hook now catches them alongside the registered hotkeys.
- Dark Souls Remastered saves weren't found when Documents is redirected (for example to OneDrive): `%Documents%` now comes from Windows' known folder.
- Copying didn't work anywhere in the app (the clipboard feature wasn't built in). The activity log also has a right-click **Copy all**.
- Lies of P wasn't detected as running: its process is `LOP-Win64-Shipping.exe`.
- Process hints may include folders (`Dark Souls II/Game/DarkSoulsII.exe`), matched against the end of the process's full path.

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
