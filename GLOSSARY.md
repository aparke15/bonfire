# Bonfire

A practice tool that keeps snapshots of Souls-like game saves so a player can quickly save, quickload and restore them.

## Language

### Snapshots and where they live

**Backup root**:
The one directory where the app keeps every game's snapshots, folders, quick slot and trash.
_Avoid_: snapshot folder, backups folder

**Snapshot**:
One stored copy of a game's save files, together with its metadata (kind, label, folder).
_Avoid_: backup (as a noun), save

**Snapshot ID**:
The name of a snapshot in the backup root, written `<game>/<name>`. It stays the same while the snapshot is in the trash, and no two snapshots of a game ever share one.
_Avoid_: reference, snapshot path

**Loose snapshot**:
A snapshot directory outside the backup root, such as one written with `--out`. It has no snapshot ID and can be shown and restored, but not labeled, filed, trashed or used for quickload.

**Snapshot store**:
The single owner of what is in the backup root and how it is laid out.

**Trash**:
A location in the backup root for deleted snapshots that can still be restored. It is not a separate store.

**Location**:
An optional place in the game a snapshot was taken, such as "Altus Plateau", typed by the player or read from the save. It is independent of the snapshot's folder and doesn't protect it from retention.
_Avoid_: area, region (as field names)

**Attempt count**:
How many times a snapshot has been successfully quickloaded. It is stored with the snapshot, so it survives restarts and the trash.
_Avoid_: tries, deaths

### Kinds of snapshot

**Manual snapshot**:
A snapshot the player asked for, such as with **Back up now**. Retention never removes it.
_Avoid_: backup

**Quicksave**:
A snapshot taken with the quicksave hotkey or command. Each one becomes the quick slot.

**Quick slot**:
The one snapshot per game that quickload restores. Usually the newest quicksave, but the player can point it at any snapshot of the game.
_Avoid_: current quicksave, pointer

**Auto-backup**:
The per-game feature that takes a snapshot whenever the save changes, and the snapshots it takes. It takes none when an identical snapshot already exists.
_Avoid_: autosave (that's the game's own)

**Safety snapshot**:
A snapshot of the save a restore or quickload is about to overwrite, taken just before it does so. It is skipped when an identical snapshot already exists.

**Retention**:
How many quicksaves, auto-backups and safety snapshots each game keeps. Older ones are removed as new ones arrive, unless they're labeled, filed in a folder, or the quick slot.

### Practising

**Quitout**:
Sending a running game straight to the title screen from in game. Bonfire does it by setting the game's own quit request in its memory, only while a character is loaded. Quickload can quit out first. Write "quitout" for the noun and "quit out" for the verb.
_Avoid_: instant quit, QO, quit-out (as a noun)

**In game**:
A character is loaded, so the game isn't at the title screen or a loading screen. Instant quitout acts only then.
_Avoid_: playing, ingame
