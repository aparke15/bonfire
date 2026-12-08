# Soft Souls Saver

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
