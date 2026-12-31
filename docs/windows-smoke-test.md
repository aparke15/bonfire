# Windows Manual Smoke Test

This checklist is for a real Windows Steam machine. It does not require an installer.

## Setup

1. Unzip `bonfire-windows-x86_64.zip` into a writable folder, for example `C:\Users\<you>\Downloads\bonfire`.
2. Open PowerShell in the unzipped folder.
3. Make sure Steam is installed and at least one supported game is installed:
   - Elden Ring
   - Lies of P
   - Dark Souls III
4. Close the game before testing backup or restore writes.

## CLI Smoke Test

Run detection:

```powershell
.\savectl.exe detect
```

Expected: installed supported games are listed. If nothing is listed, verify Steam is installed normally and the game is installed in Steam.

Show config:

```powershell
.\savectl.exe show-config
```

Expected: the backup root is shown. By default it is `%LOCALAPPDATA%\soft-souls\data\backups`.

Check process/activity warnings:

```powershell
.\savectl.exe check-running ds3
```

Expected: reports whether the selected game appears to be running. Try once with the game closed and, if practical, once with it open.

Preview a backup:

```powershell
.\savectl.exe backup ds3 --dry-run
```

Expected: the source save directory, the planned snapshot ID and the save files are shown. Use another supported slug if DS3 is not installed: `elden-ring` or `lies-of-p`.

Create a backup:

```powershell
.\savectl.exe backup ds3
```

Expected: `<backup root>\<game-slug>\<timestamp>\payload.zip` and `metadata.json` are created.

List and inspect snapshots:

```powershell
.\savectl.exe list-snapshots ds3
.\savectl.exe show-snapshot ds3/<timestamp>
```

Expected: the new snapshot appears and can be inspected.

Preview restore only:

```powershell
.\savectl.exe plan-restore ds3 ds3/<timestamp>
.\savectl.exe restore ds3 ds3/<timestamp> --dry-run
```

Expected: destination, file count, warnings, and safety-backup information are shown. Blocking warnings should prevent actual restore.

Perform restore only if you intentionally want to test writes:

```powershell
.\savectl.exe restore ds3 ds3/<timestamp>
```

Expected: restore completes and creates a safety backup first if an existing save directory is replaced.

Instant quitout, in Dark Souls Remastered, Dark Souls II, Scholar of the First Sin, Dark Souls III, Sekiro or Elden Ring (Elden Ring started without Easy Anti-Cheat):

```powershell
.\savectl.exe quitout ds3                 # at the title screen
.\savectl.exe quitout ds3                 # with a character loaded
.\savectl.exe quickload ds3 --quit-out    # with a character loaded and a quicksave
```

Expected: at the title screen nothing happens and the command says no character is loaded. In game, the game returns to the title screen at once. With `--quit-out`, the game returns to the title screen, the command waits for its save, and then loads. Continuing then puts you at the quicksave. Elden Ring started with Easy Anti-Cheat is refused with a message that names it.

## UI Smoke Test

Run:

```powershell
.\saveui.exe
```

Expected:

- Detected supported games appear in the left pane.
- Selecting a game shows snapshots for that game.
- Under **Settings → Practice & hotkeys**, recording Ctrl and the numpad's 5 gives `Ctrl+Numpad5`, which works in game while the main row's Ctrl+5 does nothing. The numpad's 5 alone isn't recorded.
- With no supported game running, the status bar's hotkey pill ends in **waiting for a game**. The quicksave key pressed in another program reaches that program (**F5** refreshes a browser page) and adds no Activity line.
- With a game running and its window in front, the quicksave key quicksaves. After Alt+Tab to another program, the key reaches that program and adds no Activity line. Back in the game it quicksaves again, right after the switch. The same holds in Dark Souls III or Sekiro, where the keyboard hook delivers the key.
- With Bonfire closed to the tray, a game started afterwards gets its hotkeys within about 10 seconds. After the game exits, the keys reach other programs again.
- The tray menu's **Quicksave** works with no game running, on the game marked **Hotkey target**.
- Backup creates a new snapshot.
- Plan restore shows destination, file count, warnings, and blocking conditions.
- Restore is disabled until the restore confirmation checkbox is checked and the plan has no blocking warnings.
- With a quitout key set under **Settings → Practice & hotkeys**, pressing it in game goes to the title screen, with a sound and an Activity line. At the title screen it plays the failure sound. With **Quickload quits out first** on, the quickload key in game quits out and then loads. Pressing it within a second of the quitout key still puts you at the quicksave after Continue. At the title screen it loads and mentions loading screens.
- With **Play a sound** on, quicksave plays two notes going up, quickload three notes going down, quitout one note sliding down, and a failure (quickload with no quicksave, or quitout at the title screen) the same low note twice. They are quiet next to the game but audible, and sound the same after changing the scheme under Windows **Sound → Sounds** to **No Sounds**. Quicksave followed at once by quickload plays both sounds in full, one after the other. With **Play a sound** off there is none.
- `cargo run -p saveui --example sounds` plays the four a second apart, without a game.
- With Bonfire closed to the tray and the game in borderless or windowed mode, the quicksave key puts a dark band across the middle of the game's screen reading **You saved**, and the quickload key one reading **You loaded**, each for about two seconds. The quitout key shows a small notice in the top right corner, *Quit out*. The game keeps the focus throughout (it doesn't pause, minimize or lose the mouse), and clicking where the band or the notice is reaches the game. A failure, such as the quitout key at the title screen, is a small notice outlined in red that gives the reason and stays about four seconds. A second key press while one shows replaces it. None of them is in the taskbar or Alt+Tab. With **Settings → Notifications → Show what happened over the game** off, none shows.

## Useful Overrides

For testing against a copied Steam folder, set a Steam root override before launching commands:

```powershell
$env:soft_souls_steam_root = "D:\Steam"
.\savectl.exe detect
```

Unset it when done:

```powershell
Remove-Item Env:soft_souls_steam_root
```

## Notes

- The release bundle embeds the game manifest at compile time; no separate asset file is required.
- This is a zip bundle only. There is no installer, code signing, auto-update, tray app, daemon, or background watcher.
- Windows support still needs real-machine validation across common Steam library layouts and game installs.
