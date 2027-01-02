# Bonfire User Guide

Bonfire backs up your saves and turns them into practice checkpoints: quicksave before a boss, quickload after you die, without touching files by hand. It works with these Steam games on Windows and on Linux through Proton:

Dark Souls Remastered, Dark Souls II, Dark Souls II: Scholar of the First Sin, Dark Souls III, Sekiro, Elden Ring (including Seamless Co-op), Armored Core VI, Elden Ring Nightreign and Lies of P.

The app is `saveui`. A command-line tool, `savectl`, does everything the app does and suits scripts and desktop keybindings.

## Install

Download the archive for your system from the project's GitHub Releases page, plus its `.sha256` file if you want to check the download (`sha256sum -c <file>.sha256` on Linux; on Windows compare `Get-FileHash <file>` with the file's contents).

### Windows

1. Unzip it somewhere permanent, for example `C:\Program Files\Bonfire` or `%LOCALAPPDATA%\Programs\Bonfire`. Don't run it from Downloads: Windows remembers tray-icon and startup choices per program location.
2. Run `saveui.exe`.

The builds aren't code-signed yet, so Windows SmartScreen may say it "protected your PC". Choose **More info**, then **Run anyway**. If Windows blocked the zip itself, right-click it before unzipping, choose **Properties**, and tick **Unblock**.

### Linux

```sh
tar -xzf bonfire-<version>-x86_64-unknown-linux-gnu.tar.gz
cd bonfire-<version>-x86_64-unknown-linux-gnu
./install.sh
```

`install.sh` installs for your user only (no root): the programs into `~/.local/bin`, plus an app-menu entry and icon. `./install.sh --uninstall` removes them again and leaves your backups and settings alone. You can also run `./saveui` straight from the folder.

The app needs an X11 or Wayland desktop. It runs on any distribution with glibc 2.39 or newer, such as Ubuntu 24.04, Fedora 40 or SteamOS 3.7.

## First run

The app finds your Steam libraries and lists the supported games you have installed in the navigator on the left. If no games are found, use **Refresh** or choose **Set Steam folder…** to open **Settings → Locations on disk**. Select a game to see where its saves are. Hover over the icons beside a game to see whether it's running, is the hotkey target, has auto-backup on or has a problem. If no save folder exists yet, start the game, play until it saves once, then choose **Refresh**.

Use **Refresh** at the bottom of the navigator to scan again. Open **Settings** with the gear or **Ctrl+,**. Click the gear again, press **Esc**, or click **✕** to close Settings.

The game header shows the save path and marks a running game with a **Running** chip and a green dot. Open the header's **⋯** menu to open the game's save or backup folder in your file manager, copy the save path or choose a **Steam account**.

If several Steam accounts have saves for the game or you've already chosen an account, the picker is also next to the save path. Backups and quickloads use the chosen account's saves. The choice is saved in `config.toml` under `[steam_ids]`, so `savectl` uses the same account.

Your snapshots are kept in:

| | Linux | Windows |
| --- | --- | --- |
| Snapshots | `~/.local/share/soft-souls/backups` | `%LOCALAPPDATA%\soft-souls\data\backups` |
| Settings | `~/.config/soft-souls/config.toml` | `%APPDATA%\soft-souls\config\config.toml` |

The folders are called `soft-souls` because the app used to be Soft Souls Saver.

You can change the snapshot folder in **Settings**.

## Practising a boss

FromSoft games read your save when you continue from the title screen, and write it again as you play. That gives the practice loop:

1. **Quicksave** where you want to come back to, such as in front of the fog wall: press **F5**, the tray menu's **Quicksave**, or the button in the app. You can do this while playing; the copy waits until the game has finished writing.
2. Fight. When you die (or win and want another go), **quit to the title screen**, or press your quitout key (see [Instant quitout](#instant-quitout)).
3. **Quickload**: press **F9**. A sound and a notification confirm it.
4. Continue from the title screen. You're back at your quicksave.

The timing matters at step 3. The game reads the save when you continue, and writes its own state back soon after. In Elden Ring, a quickload made at the title screen counts as long as it lands before the "updating save data" message that appears after the online login prompt. If you quickload while in the game, the game will overwrite it.

The checkpoint card at the top of the game view shows what **Quickload** will restore — your **quick slot** — with **Quicksave** and **Quickload** buttons that display your configured hotkey keycaps whenever hotkeys currently route to that game. Click the card's headline to select and scroll to that snapshot in the list. The app switches to **All snapshots** if the current folder hides the snapshot and enables its kind if a kind filter hides it. While the game is running, the card's border glows and shows a dismissible title-screen reminder. The border flashes when a quicksave or quickload lands from the card, a hotkey or the tray. When your Steam client has cached library hero art for the game, the card shows it behind a theme-matched scrim. After you quickload a checkpoint, the card also shows **attempt *n*** (hidden at 0); turn off **Show attempt count** under **Settings → Practice & hotkeys** to hide it on the card.

Quicksaves rotate: the app keeps the last 10 per game by default. Use **Older**, **Newer** and **Newest** on the checkpoint card to step the quick slot through your quicksaves in time order, or click the space to the left of any snapshot in the list (including manual snapshots) to make it the quick slot until you quicksave again. A small marker in the game's own style marks the current quick slot: a flame on a coiled stem (Dark Souls), a point of light (Elden Ring, Nightreign), a carved idol (Sekiro), a lantern (Lies of P), a diamond (Armored Core VI) or a plain flame for any other game.

### The details panel

Click a snapshot to open its details on the right: its label, kind and time, folder, location (with a **Set…** button), attempts (when above 0), Steam account, notes, any warnings, whether its archive matches its checksum, and its files. Click the label to rename it; press **Enter** or click elsewhere to save, **Esc** to cancel, and clear it to remove the label. **Make quick slot**, **Restore…** and **⋯** (the snapshot menu) are at the bottom. Press **Esc** or the **✕** to close the panel; click the snapshot again to reopen it. In a narrow window, the details float over the list instead.

The archive is checked when the panel shows a snapshot, and again before a restore, not every time you click a row, so moving quickly through the list stays quick.

### Sorting and filtering snapshots

- **Sort any column**: click a column header (**Label**, **Kind**, **Folder**, **Location**, **When**, **Attempts**, or **Size**) to sort the table, and click again to reverse. **When** starts newest first, **Attempts** and **Size** start largest first, and text columns start A→Z (labels use natural order so "Attempt 2" comes before "Attempt 10", unlabelled snapshots stay last, folders follow your folder order with Unfiled last, and snapshots without a location come last). Your sort order is saved separately for each game in `config.toml` under `[app.snapshot_sort]`, and selection follows the snapshot you picked.
- **Filter by kind**: open the **Kinds ▾** popover to show or hide **Manual**, **Quick**, **Auto**, and **Safety** snapshots (safety snapshots are hidden by default; incomplete snapshots always stay visible). Your choice is saved across launches.
- **Filter by text**: press **Ctrl+F** (or click the **Filter…** field) to match snapshots by label, folder, location, kind, or date. Press **Esc** or click **Clear filter** to remove the text filter. If no snapshots match and some kinds are hidden, **Reset kinds** shows every kind, including Safety. Counts in the navigator always stay unfiltered.

### The snapshot menu

Right-click a snapshot (which also selects it), click the **⋯** at the end of its row, or press **Shift+F10** or the **Menu** key on the selected snapshot to open its menu:

- **Make quick slot**: quickload restores this snapshot until you quicksave again. On the current quick slot it reads **Quick slot**, ticked.
- **Restore…**: selects it and opens the [Restore dialog](#backups-and-restores).
- **Rename**: edits its label right in its row (see [Renaming a snapshot](#renaming-a-snapshot)).
- **Move to**: **Unfiled**, any folder (the current one is ticked), or **New folder…**, which creates a folder and moves the snapshot into it.
- **Set location…** (**L**): sets where in the game the snapshot was made; see [Locations](#locations).
- **Reset attempts**: sets a snapshot's quickload attempt count back to 0, with an 8-second **Undo** toast (**Ctrl+Z**). Disabled when the count is already 0.
- **Copy a character from this…** (Elden Ring, Sekiro and the Dark Souls games): opens **Characters** with this snapshot to copy from.
- **Copy snapshot ID**, for `savectl`.
- **Show in file manager**: opens the snapshot's folder on disk.
- **Delete**: moves it straight to the Trash without asking to confirm, with an 8-second **Undo** toast (**Ctrl+Z**).

An incomplete snapshot only offers **Copy snapshot ID**, **Show in file manager** and **Delete**. While a backup, restore or other change is running, items that would change something wait until it finishes.

### Selecting several snapshots

**Ctrl**-click snapshots to add or remove them one at a time, **Shift**-click to select everything between the last one you clicked and this one, or press **Ctrl+A** to select every snapshot in the list. The details panel keeps showing the one you clicked last. With several selected, the menu's **Move to**, **Set location…**, **Copy snapshot IDs** and **Delete** act on all of them (one **Undo** puts them all back); the other items need a single snapshot. Snapshots hidden by a new filter drop out of the selection.

### Renaming a snapshot

Press **F2**, double-click the label, or choose **Rename** in the snapshot's menu to edit the label in its row, with the old label selected so you can type straight over it. Press **Enter** or click elsewhere to save, **Esc** to cancel, and clear it to remove the label. While you type, no other shortcut fires. The first time you label a quicksave, auto-backup or safety snapshot, the toast reminds you that labelled snapshots are kept until you delete them.

### Keyboard shortcuts

These work in the game view while you aren't typing in a field and no dialog or menu is open. The app never takes your quicksave, quickload and quitout hotkeys for itself.

| Key | Does |
| --- | --- |
| **↑ ↓**, **Home End**, **PgUp PgDn** | move the selection; add **Shift** to select a range |
| **Ctrl+A** | select every snapshot in the list |
| **Enter** | make the selected snapshot the quick slot |
| **Ctrl+R** | **Restore…** the selected snapshot |
| **F2** | rename it |
| **M** | open **Move to** at its row |
| **L** | **Set location…** for it (or every selected snapshot) |
| **Del** | move it (or every selected snapshot) to the Trash, and select the next one |
| **Space** | show or hide the details panel |
| **Esc** | close the details panel, then clear the selection, then clear the filter |
| **Shift+F10** or **Menu** | open the snapshot menu |
| **Ctrl+F** | filter the list |
| **Ctrl+Z** | undo, while an **Undo** toast is showing |
| **Alt+←** / **Alt+→** | step the quick slot to the older / newer quicksave |
| **Ctrl+1**…**Ctrl+9** | switch to the first to ninth game in the navigator |
| **Ctrl+Shift+N** | new folder |
| **Ctrl+,** | Settings |
| **Ctrl+`** | the Activity drawer |

Every quickload first keeps the save it replaces as a *safety* snapshot, unless that exact save is already stored. A mistaken quickload is never a lost save.

## Instant quitout

Instant quitout sends the game straight to the title screen, without the quit menu and its wait. Bonfire sets the game's own quit request in its memory, which is what the quit menu does. It works in Dark Souls Remastered, Dark Souls II, Scholar of the First Sin, Dark Souls III, Sekiro and Elden Ring, but not in Armored Core VI, Nightreign or Lies of P.

It has no key until you give it one: under **Settings → Practice & hotkeys**, record a key in the **Quitout** row, and **Clear** removes it again. While a character is loaded, the key quits out and you get a notification and the quitout sound, one soft note sliding down. At the title screen or on a loading screen it does nothing and plays the failure sound.

**Quickload quits out first**, in the same place, turns the practice loop into one key. In game, quickload quits to the title screen, waits until the game has finished writing its save, then loads your quick slot. Continue, and you're back at your checkpoint. At the title screen it loads at once, as before. When the quitout fails, nothing is loaded.

A loading screen looks the same to Bonfire as the title screen, so quickload loads there too and the message reminds you: if the game was on a loading screen, quit out and quickload again, because the game carries on with the save it had.

- **Play offline.** Bonfire refuses a game running with Easy Anti-Cheat, because writing to its memory could put your account at risk. In Elden Ring, start the game without Easy Anti-Cheat to use it. The game is then offline.
- **A game update** can move what Bonfire looks for. Quitout then says it couldn't find part of the game and that the version isn't supported yet. Everything else keeps working.
- **Windows**: if the game runs as administrator, Bonfire has to as well (see [Windows](#windows)).
- **Linux**: Bonfire reads and writes the game's memory through `/proc`. Most distributions let only a program's parent do that (`kernel.yama.ptrace_scope = 1`), so the first quitout fails and says why. To allow it, do one of these:
  - Allow it until the next reboot with `sudo sysctl kernel.yama.ptrace_scope=0`, or for good with a file in `/etc/sysctl.d/`. Either way, any program of yours can then read any other program's memory, as was usual before Yama.
  - Allow only Bonfire, with `sudo setcap cap_sys_ptrace=eip ~/.local/bin/saveui`. Do the same for `savectl` if your desktop keys run it. An update replaces the files, so run it again after each one. File capabilities don't work on a partition mounted `nosuid`.

  With `ptrace_scope = 3`, only a reboot allows it.

From the command line: `savectl quitout elden-ring` quits out, and `savectl quickload elden-ring --quit-out` quits out first.

## Backups and restores

If the game has a save folder and no snapshots yet, the snapshot view shows your configured quicksave key when hotkeys are enabled. You can also choose **Quicksave** in the app.

- Click **+ Back up** above the snapshot table to make a manual snapshot in the folder you're viewing. From **All snapshots**, **Unfiled** or **Trash**, it goes to **Unfiled**. Manual snapshots are never deleted automatically.
- Click the arrow next to **+ Back up**, or press **Ctrl+B** when you're outside a text field, menu or dialog, to add a label, choose a different folder or enter an in-game location. You can also choose a location from the ones already saved for the game. Press **Enter** or click **Back up** to save, or **Esc** to cancel.
- The new snapshot is selected when it's visible. If the current view or filters hide it, click **Show snapshot** in the toast to see it.
- Turn on **Auto-backup** in the game header to snapshot the save whenever it changes and once more when the game exits, as long as the app is running. It skips saves that are already stored. The last 20 per game are kept.
- **Restore** a snapshot with **Restore…** in its details or its menu. The Restore dialog checks the snapshot, then lists where it goes, the files it will write and anything to watch out for. Tick **Replace my current save with this snapshot** and choose **Restore**; **Enter** never confirms it. While the game is running, a restore is refused unless you tick that the game is at the title screen; the same timing as quickload applies. Changing the Steam account closes the dialog, since the plan was for the other account.

Only the save files are restored. Anything else in the save folder, such as Steam's `steam_autocloud.vdf` or graphics settings, is left as it is.

How many quick, auto and safety snapshots to keep is in **Settings** (0 keeps all of them). Older ones are deleted as new ones arrive, except snapshots you've labeled or filed in a folder: those are kept until you delete them.

## Folders

Folders group a game's snapshots, for example "Bosses", "Any%" or "Co-op". The **Folders** section in the navigator shows **All snapshots**, **Unfiled**, the selected game's folders and **Trash**, each with a count. Kind filters leave these counts as they are.

- Click the folder-plus button beside **Folders** or press **Ctrl+Shift+N**, enter a name, then choose **Create**. If the folder already exists, choose **Open** to go to it.
- Click a folder to see only its snapshots. **+ Back up** while viewing a folder puts the new snapshot into it. An empty folder offers **Back up into this folder** when the game has a save folder, and **All snapshots** to go back. **Unfiled** shows snapshots in no folder, and **All snapshots** shows every snapshot outside the Trash.
- To move a snapshot, use **Move to** in its [menu](#the-snapshot-menu), which is also under **⋯** in its details. **Move to ▸ New folder…** creates a folder and moves the snapshot into it in one go.
- Right-click a folder in the navigator and choose **Rename…** or **Remove…**. If you enter the name of another folder, choose **Merge** to combine them. Removing a folder keeps its snapshots under **Unfiled**.

Filed snapshots are never rotated out, so a quicksave you move into a folder stays.

## Locations

A location is a free-text place name on a snapshot, such as "Stormveil Castle", separate from its folder. Use it to find every snapshot made in one place, whatever folder each is in.

- Choose **Set location…** in a snapshot's [menu](#the-snapshot-menu), press **L**, or click **Set…** beside **Location** in its details. Type a place or click one of the game's locations suggested under the field, then press **Enter**. Leave the field empty to clear the location, and press **Esc** to cancel. With several snapshots selected, it sets them all.
- The **Locations** section in the navigator, under the folders, lists each location in use with its count. It is hidden until a snapshot has a location. Click a location to see all its snapshots across folders, with a **Folder** column. **+ Back up** while viewing a location gives the new snapshot that location.
- Right-click a location and choose **Rename…** to rename it on every snapshot of the game, the Trash included. If you enter another location's name, choose **Merge** to combine them.
- Setting or renaming a location shows an 8-second **Undo** toast (**Ctrl+Z**) that puts the old location back.
- Names ignore letter case and surrounding spaces when grouped, so "stormhill" and "Stormhill" are one location, shown with the first spelling used.
- **Elden Ring** fills in the location for you: each new snapshot gets the place where the character you're playing is and the Site of Grace where they last rested, such as "Limgrave — Agheel Lake North" or "Stormveil Castle — Secluded Cell". The character is the one whose play time changed since the last snapshot of the same Steam account, or one created since. If Bonfire can't tell the grace (or it's from a mod), the location is just the place, such as "Limgrave". If it doesn't know the place, it's just the grace. If it knows neither, there's no location. A location you type always wins, and editing a detected location makes it yours. Each place and grace pair is its own location under **Locations**.
- **Sekiro** fills in the area where the character you're playing is, such as "Ashina Outskirts" or "Senpou Temple, Mt. Kongo", named as the game names it. As in Elden Ring, the character is the one whose play time changed since the last snapshot. If Bonfire can't tell, there's no location. A location you type always wins.
- **Dark Souls III** does the same, with areas such as "Firelink Shrine" or "The Ringed City", including both DLCs' areas.
- **Dark Souls Remastered** does the same, with areas such as "Northern Undead Asylum" or "Darkroot Basin".
- **Dark Souls II** and **Scholar of the First Sin** do the same, with areas such as "Majula" or "Aldia's Keep".

Locations don't keep quick, auto or safety snapshots from being rotated out; the dialog says so when it applies. Labels and folders keep them.

## Deleting and the trash

**Delete** in a snapshot's menu moves it straight to the game's **Trash** without asking for confirmation, and shows a toast with **Undo** for 8 seconds (or press **Ctrl+Z** while the toast is visible). Moving or renaming a snapshot also shows an 8-second **Undo** toast that puts it back in its previous folder or restores its previous label.

To restore a deleted snapshot later, choose **Trash** in the navigator. The Trash uses the same table with **Label**, **Kind**, **Deleted**, **Expires** and **Size** columns (sorted by newest deleted first; click any header to re-sort for the session). Right-click a row or click its **⋯** to choose **Restore from Trash** (putting it back as it was) or **Delete for good…**. Snapshots stay in the trash for 30 days by default; change the retention under **Settings → Trash**, where 0 keeps them until you delete them for good. Use **Empty trash…** in the toolbar to remove everything in the Trash at once. Both **Delete for good…** and **Empty trash…** open a confirmation dialog where you tick that you understand it can't be undone; **Enter** never confirms them.

When the Trash is empty, the view shows how long deleted snapshots are kept and offers **All snapshots** to go back.

Deleting the quick slot makes quickload fall back to the newest remaining quicksave, and the toast names what quickload now restores (or says no quick slot is left). Choosing **Undo** restores the snapshot from the Trash and makes it the quick slot again. A snapshot that was the quick slot when you deleted it shows a dimmed quick-slot marker in the Trash during that session.

## Moving characters (Elden Ring, Sekiro and the Dark Souls games)

Elden Ring, Sekiro, Dark Souls Remastered, Dark Souls II, Scholar of the First Sin and Dark Souls III each keep up to 10 characters in one save. The **Characters** tab (next to **Snapshots**) copies a character from your save, or from any snapshot, into a slot of your save:

1. Close the game.
2. Under **Copy from**, pick **Your save (live)** or a snapshot (or choose **Copy a character from this…** in a snapshot's menu), then the character. If there are Seamless Co-op saves too (Elden Ring, Dark Souls III), pick the file; the character goes into the same file of your save.
3. Under **Into your save**, pick a slot. An empty slot is simplest; to overwrite a character, tick **Replace**.
4. Choose **Copy character**.

Sekiro's characters have no names or levels, so they're listed by where they are and how long they've been played, such as "Ashina Outskirts, 3 h 05 min played". Only `S0000.sl2` is changed; the game's `.bak` copy is left as it was. The Dark Souls games' characters are listed by name and level, as Elden Ring's are. Only the main save file is changed: `DRAKS0005.sl2`, `DARKSII0000.sl2`, `DS2SOFS0000.sl2` or `DS30000.sl2` (or Dark Souls III Seamless Co-op's `DS30000.co2`).

Your save is kept as a safety snapshot first, so a copy can be undone by restoring that snapshot. Uses:

- Duplicate a character to practice with, leaving the original alone.
- Bring back a character from an old backup without losing the others.
- Import a friend's character, or one from another Steam account: the app gives the copy your account's ID, which the game requires. Dark Souls Remastered's and Dark Souls II's characters don't record the account, so there the character is copied as it is. Only import characters you trust; a character with impossible items can get flagged online.

From the command line: `savectl characters elden-ring` lists the slots, and `savectl copy-character elden-ring --from-slot 1 --to-slot 2` copies (add `--from-snapshot <id>` to copy from a snapshot, `--replace` to overwrite). For the other games, use `sekiro`, `ds1r`, `ds2`, `ds2-sotfs` or `ds3` instead of `elden-ring`.

## Hotkeys

The defaults are **F5** for quicksave and **F9** for quickload. [Instant quitout](#instant-quitout) has no key until you give it one. Change them in **Settings** using names like `F6`, `Ctrl+F9` or `Alt+Shift+KeyQ`.

Numpad keys work together with **Ctrl** or **Alt**, with Num Lock on: hold **Ctrl** and press the numpad's **5** to record `Ctrl+Numpad5`. On Linux, Bonfire can't tell the numpad's keys from the main row's, so it records `Ctrl+5`; click **Use numpad** next to it. The numpad's `*` can't be recorded there, nor its decimal key where that types a comma. The numpad's **Enter** always counts as the main **Enter**.

The keys are hotkeys only while a supported game is running. With no game running Bonfire lets go of them: **F5** refreshes a browser page as usual, and Bonfire does nothing when it's pressed. On Windows the game's window must also be in front, so the keys go back to other programs as soon as you switch away from the game, and come back when you return to it. On Linux they are Bonfire's in every window for as long as a game runs.

Bonfire checks which games are running every 2 seconds while its window is open and every 10 seconds from the tray, so the keys can take up to that long to start working after a game starts. After the last game exits on Linux, the keys can stay Bonfire's for as long; pressed then, they do nothing.

Hotkeys act on the only supported game that's running. When several games are running, turn on **Hotkey target** in the game header for the one they should act on. The tray menu's **Quicksave** and **Quickload** also work with no game running, and act on the hotkey target then. The hotkey pill at the left of the status bar shows which game the keys will act on, or **waiting for a game** when none is running. Hover over it for registration details. Another program that already holds one of the keys only shows there once a game has been in front, because Bonfire doesn't ask for the keys before that.

While a game runs (on Windows, while it's in front), other programs won't see these keys. Pick keys your game doesn't need.

### Linux and Wayland

- **X11 desktops**: hotkeys work everywhere.
- **Wayland desktops**: the app listens for its keys through XWayland. Proton games run under XWayland, so the keys work while the game has focus. That's the case that matters, and it was tested on sway.
- On Wayland the app also offers the shortcuts to your desktop's shortcut service where one exists. That service keeps the keys for the whole session and can't hand them back, so with no game running they stay taken from other programs there; Bonfire only does nothing when they're pressed.
  - **KDE and GNOME** may ask you to confirm the shortcuts the first time.
  - **Hyprland** ignores the suggested keys; bind them yourself in `hyprland.conf`:
    ```
    bind = , F5, global, io.github.aparke15.SoftSoulsSaver:quicksave
    bind = , F9, global, io.github.aparke15.SoftSoulsSaver:quickload
    bind = , F8, global, io.github.aparke15.SoftSoulsSaver:quitout
    ```
    The `quitout` shortcut exists only while quitout has a key in **Settings**.
  - **sway and other wlroots desktops** have no such service; the XWayland keys above still work in games. To bind keys at the desktop level instead, run the command-line tool, for example in sway's config: `bindsym F5 exec savectl quicksave elden-ring`.
- **gamescope** gives a game an X server of its own. Bonfire finds it and takes the keys there too. That includes the Steam Deck's Game Mode, see below.

### Steam Deck

Hotkeys work in Game Mode, where you press them with the Deck's back buttons. Nothing runs in the background there and there is no tray, so Bonfire has to be open beside the game:

1. In Desktop Mode, add Bonfire to Steam: **Games → Add a Non-Steam Game to My Library**, then pick Bonfire.
2. In Game Mode, open your game's page, then the controller icon and **Edit Layout**. Under **Back Grips**, give **L4** the keyboard key **F5** (quicksave) and **R4** the key **F9** (quickload), or the keys you have in Bonfire's **Settings**.
3. If the layout has several action sets, such as **Game** and **Menu** in Dark Souls III's, map the buttons in each of them. A button you map in one set only does something else in the others, and you quickload from the title menu.
4. Start Bonfire, press the **Steam** button, and start the game from your library. Leave Bonfire running.

The keys start working up to 10 seconds after the game does. Listen for Bonfire's sounds: Game Mode doesn't show its notifications.

### Windows

Hotkeys work while a supported game has focus, including Dark Souls III and Sekiro, which block ordinary hotkeys: the app also watches the keyboard directly. With any other window in front, including Bonfire's own, the keys belong to that window.

The exception is a game that runs as administrator, which it also does when Steam does. Windows hides its key presses from programs that aren't administrator. Bonfire shows a warning icon beside the game with a **hotkeys blocked** tooltip and records the warning in Activity. Either start Steam and the game normally, or right-click Bonfire and choose **Run as administrator**. A copy already running in the tray quits and the new one takes over.

If a key press arrives through more than one of these, it still counts once.

## The tray icon

Closing the window keeps the app running in the tray, so hotkeys and auto-backup keep working. Left-click the icon to bring the window back; its menu also has **Quicksave**, **Quickload** and **Quit**. Unlike the hotkeys, the menu works with no game running.

- **Windows** puts new tray icons in the hidden overflow area behind the **^** arrow. Drag the icon onto the taskbar to keep it visible, or turn it on under **Settings → Personalization → Taskbar → Other system tray icons**.
- **Linux** needs a tray: KDE has one, waybar needs its `tray` module, and GNOME needs the AppIndicator extension. Without a tray, closing the window quits the app.

Running the app again while it's already running just brings its window forward. In **Settings** you can also start it in the tray, start it when you log in, or make closing the window quit.

## Themes

Pick a theme at the top of **Settings**. It applies right away and is saved as you pick it, so you can try a few with the list open.

**System** (the default) follows your desktop's light or dark mode. On Linux that needs a desktop with a settings portal, which KDE and GNOME have; without one, System is dark. There are 13 dark and 13 light themes, with a high-contrast one of each (**High contrast** and **Daylight**).

To make your own, choose **New theme**. Give it a name and pick three colors: background, text and accent. The app works out the rest (buttons, lines, secondary text, warnings) and shows it as you go. Colors that would be hard to read can't be saved, and the builder says what's wrong. **Start from** copies the colors of another theme.

**Edit** and **Delete** appear next to the picker while one of your own themes is in use. They're kept in `config.toml`, so you can copy one to another computer or send it to someone:

```toml
[app.themes."Blood moon"]
background = "#1a0808"
text = "#f5e6e0"
accent = "#e5484d"
```

Under **Settings → Appearance**, **Show game art** (on by default) controls whether the checkpoint card shows the game's Steam library hero art. Art comes only from images your own Steam client has already cached locally (nothing is downloaded or bundled); games without cached hero art show the plain card.

## Notifications and sounds

After every quicksave, quickload and quitout the app shows a notification and plays a short, quiet sound. Windows holds notifications back while a fullscreen game runs (they wait in the notification center), so in-game the sound tells you what happened, and on Windows so does [the notice over the game](#the-notice-over-the-game). Each action has its own sound:

| Sound | What you hear |
| --- | --- |
| Quicksave | Two bright notes going up |
| Quickload | Three bright notes going down |
| Quitout | One soft note sliding down |
| Anything that failed | The same low note twice |

The sounds are Bonfire's own, so they don't change with the Windows sound scheme or the desktop's sound theme. On Windows their volume follows Bonfire's entry in the volume mixer. Notifications and sounds can each be turned off under **Settings → Notifications**; **Play a sound** covers all four.

On Linux the sounds are played by the first of `paplay`, `pw-play`, `canberra-gtk-play` and `aplay` that works. Most desktops have at least one. Without any of them there is no sound.

### The notice over the game

On Windows Bonfire also shows what happened over the game, for a second and a half:

- A quicksave and a quickload put a dark band across the middle of the screen with **You saved** or **You loaded** in large red letters.
- A quitout shows a small notice in the top right corner, *Quit out*. So does a quickload that has more to tell you: it names what was loaded and says what to do next.
- Anything that failed shows the small notice outlined in red, with the reason. It stays four seconds.

A new one replaces the one showing.

They go on the screen of the window in front, which is the game when you press a hotkey in it. They never take the keyboard or the mouse from the game: clicks go through them, and they aren't in the taskbar or Alt+Tab. They work with Bonfire closed to the tray. The small notice uses the colors of your theme; the band always looks the same.

None of this can show over a game in **exclusive fullscreen**, which draws over every other window. Set the game to borderless or windowed to see it. In exclusive fullscreen the sound still tells you what happened.

**Settings → Notifications → Show what happened over the game** turns all of it off (`overlay = false` under `[app]`). Linux doesn't have it yet, and the setting isn't shown there.

## The activity log

The **Activity** pane lists what the app did. Drag over it to select lines and press **Ctrl+C**, or choose **Copy** (or right-click, **Copy all**) to copy all of it. The app also writes the log to `saveui.log` (**Show log file** opens its folder):

| Linux | Windows |
| --- | --- |
| `~/.local/share/soft-souls/saveui.log` | `%LOCALAPPDATA%\soft-souls\data\saveui.log` |

It starts over at 1 MB, keeping the previous one as `saveui.log.old`.

## Steam Cloud

Steam Cloud syncs your save. Restoring an older save is safe on one computer: Steam sees a changed local file and uploads it. If you also play on another computer, Steam may report a conflict the next time you launch. Choose the **local** files to keep what you restored.

The app warns about this in the Restore dialog for games whose save folder Steam Cloud manages.

## Command line

`savectl` covers the same ground. Some examples:

```sh
savectl detect                          # installed games and save folders
savectl quicksave elden-ring
savectl quickload elden-ring
savectl quitout elden-ring              # straight to the title screen
savectl quickload elden-ring --quit-out # quit out first, then load
savectl quick elden-ring --older        # step the quickload slot back
savectl backup elden-ring --label "before Margit" --folder Bosses
savectl list-snapshots elden-ring --folder Bosses
savectl move elden-ring/<timestamp> Bosses   # file a snapshot (omit the folder to unfile it)
savectl folder list elden-ring
savectl delete elden-ring/<timestamp>        # to the trash
savectl trash list
savectl trash restore elden-ring/<timestamp>
savectl restore elden-ring elden-ring/<timestamp>
savectl watch elden-ring                # auto-backup in the foreground
savectl --help
```

Add `--json` to any command for machine-readable output. The README has the full command reference.

## Troubleshooting

- **The game isn't listed.** It has to be installed through Steam. Choose **Refresh** after installing. If Steam lives somewhere unusual, set the Steam folder in **Settings**.
- **"No save folder yet."** Play until the game saves once, then choose **Refresh**.
- **"Several save directories exist."** More than one Steam account has saves on this computer. Pick the account in the game's header.
- **Quickload didn't take.** You were probably past the point where the game writes its save. Quit to the title screen, quickload, then continue.
- **Quitout does nothing.** It acts only while a character is loaded, so not at the title screen or on a loading screen. Activity says why it didn't. On Linux, see [Instant quitout](#instant-quitout) for allowing access to the game's memory.
- **"The game is running" when restoring.** Quit to the title screen and use quickload. Or tick that the game is at the title screen, or close the game first.
- **Hotkeys do nothing.** They work only while a supported game is running and, on Windows, in front; a game that has just started can take up to 10 seconds to be noticed. Check the hotkey pill at the left of the status bar. If another program already uses the key, pick another in **Settings**. If the game shows **hotkeys blocked**, see [Windows](#windows). On Wayland, see [Linux and Wayland](#linux-and-wayland).
- **A name or label shows as empty boxes.** Bonfire's own fonts cover Latin, Greek and Cyrillic. Text in other scripts, such as a character's name in Japanese, is drawn with a font installed on your system, so one has to be there for that script. Windows comes with them. On Linux, install one (for Chinese, Japanese and Korean, Noto Sans CJK: `fonts-noto-cjk` on Debian and Ubuntu, `google-noto-sans-cjk-fonts` on Fedora, `noto-fonts-cjk` on Arch) and start Bonfire again. Bonfire finds fonts through fontconfig, which every desktop has.
- **A save from another Steam account.** The Restore dialog warns about it. The game may refuse to load a save that belongs to a different account.

Problems and requests: open an issue on the project's GitHub page. Include `saveui.log` and what `savectl detect` and `savectl show-config` print, which you can trim of anything personal.
