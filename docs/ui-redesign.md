# Desktop app redesign

The spec for the `saveui` redesign. It merges four independent design proposals (Opus 5.5 "Checkpoint & Ledger", Gemini 4 Neon "Hearth & Ledger", GPT-6.2 Sol "Return Point", GPT-6.3 Astra "Afterglow") with the owner's decisions. Where this spec and a proposal disagree, this spec wins. Terms follow `GLOSSARY.md`: the snapshot quickload restores is the **quick slot**, even where the UI copy says "Quickload restores".

## Goals

1. A much calmer window: three visual weights (the checkpoint card, the snapshot table, everything else), and nothing that's used once a week on screen all the time.
2. Folders are created from a **new-folder icon** that opens a dialog, not an always-visible name field next to a disabled **Add folder** button.
3. Every snapshot action is one right-click away: make it the quick slot, restore, rename, move to a folder, set its location, delete.
4. The quick slot is marked with a small icon (the game's rest-point symbol), not the `(quickload)` text.
5. Snapshots can be sorted by any column.

Nothing the app can do today is dropped. The "Where everything went" table at the end lists every existing control and its new home.

## Layout

```
┌──────────────┬───────────────────────────────────────────────────────┬──────────────┐
│ ☀ BONFIRE    │ Elden Ring ● Running     [Auto-backup ◉] [Hotkey target] ⋯ │ DETAILS      │
│              │ ┌─────────────────────────────────────────── game art ┐ │ (only while  │
│ GAMES     ⟳  │ │ ✦ QUICKLOAD RESTORES                                 │ │  a snapshot  │
│ ● Elden Ring │ │ Margit, fog gate              [Quicksave  F5]       │ │  is selected)│
│   Dark Souls │ │ quick · today 14:21 · Bosses  [Quickload  F9]       │ │              │
│   Sekiro     │ │ ‹ Older  3 of 5  Newer ›  ⤒ Newest    attempt 18    │ │              │
│              │ └──────────────────────────────────────────────────────┘ │              │
│ FOLDERS  [📁+]│  Snapshots   Characters                                │              │
│   All     14 │  [🔍 Filter…] [Kinds ▾]                     [+ Back up ▾]│              │
│   Unfiled  6 │  ✦ │ Label ▲        │ Kind  │ Folder │ Location  │ When │              │
│   Bosses   4 │  ── Today ───────────────────────────────────────────── │              │
│   Any%     3 │    │ —              │ quick │        │ Altus Pl. │14:32 │              │
│ LOCATIONS    │  ✦ │ Margit, fog gate│ quick│ Bosses │ Stormhill │14:21 │              │
│   Stormhill 5│                                                        │              │
│   Altus Pl. 2│                                                        │              │
│   Trash    3 │                                                        │              │
│ ⚙            │                                                        │              │
├──────────────┴───────────────────────────────────────────────────────┴──────────────┤
│ ● F5 · F9 for Elden Ring 14:32:07 Quicksaved Elden Ring            ⚠ 1   Activity ▴ │
└────────────────────────────────────────────────────────────────────────────────────┘
```

| Region | egui | Shown | Contents |
| --- | --- | --- | --- |
| **Navigator** (left, ~220 px, resizable) | `Panel::left` | always | Wordmark. Games, one line each, with glyphs for running, hotkey target, auto-backup and problem (tooltips carry today's badge text). Under the selected game: **Folders** heading with the new-folder icon, then All snapshots, Unfiled and each folder with counts; **Locations** heading with each location in use and its count (hidden when no snapshot has one); Trash. Footer: Refresh and Settings icon buttons. Right-click a folder: Rename…, Remove…. Right-click a location: Rename…. |
| **Game header** | top of `CentralPanel` | always | Game name, Running chip, Auto-backup and Hotkey target toggle chips, a `⋯` game menu (Open save folder, Open backup folder, Copy save path, Steam account ▸). One dim line below with the save path; the Steam account combo appears there only when it does today (several accounts, or one chosen). |
| **Checkpoint card** | `Frame` | Snapshots and Characters tabs | See [Checkpoint card](#checkpoint-card). |
| **Tabs** | | always | Snapshots · Characters (Characters only for games that support it). |
| **Snapshot table toolbar** | | always | Filter field; **Kinds ▾** popover; **+ Back up** split button. Inside a named folder, its name and a `⋯` (Rename…, Remove…). |
| **Snapshot table** | `egui_extras::TableBuilder` or hand-rolled rows in `ScrollArea::show_rows` | always | Columns: marker gutter, Label, Kind, Folder (only in All snapshots and location views), Location, When, Attempts, Size. Day separators when sorted by When. Click a header to sort. |
| **Details panel** (right, ~280 px) | `Panel::right(..).show_animated` | only while a snapshot is selected; Esc or ✕ closes | Label (click to rename), kind, time, folder, location, attempts, Steam account, notes, warnings, integrity, files (collapsed). Actions: Make quick slot, Restore…, `⋯` (the same menu as right-click). Verification runs when the panel opens, not on every row click. |
| **Status bar** (bottom, 24 px) | `Panel::bottom(..).exact_size` | always | Left: hotkey pill, naming the game F5/F9 will actually act on now (amber if blocked or unregistered; tooltip is today's `hotkeys.details()`). Middle: the newest result line. Right: spinner while busy, unread-warning badge, **Activity** toggle. |
| **Activity drawer** | resizable `Panel::bottom(..).show_animated` | on demand (click Activity, Ctrl+`) | Today's selectable log, Copy all, Show log file, a level filter. Opens itself on the first error of a session. |
| **Toasts** | `Area` anchored bottom-right, `Order::Foreground` | transient | Results with **Undo** (8 s, or Ctrl+Z while visible). Errors stay until dismissed. |
| **Dialogs** | `egui::Modal`, one at a time (`Option<Dialog>`) | on demand | New folder, Rename folder, Remove folder, Restore, Delete for good, Empty trash, Back up with label, Set location. |
| **Settings** | replaces the central area | on demand (⚙, Ctrl+,) | Sections: Appearance, Practice & hotkeys, Backups & retention, Trash, Notifications, Window & tray, Locations on disk. A Save / Revert bar appears only when something changed. Esc closes, asking first if there are unsaved changes. Hotkey fields become "press a key" recorders. Theme choices still apply immediately. |

At narrow widths (the minimum window is 760 × 480): the details panel floats as a `Window` over the table, the table drops Size, then Attempts, then Folder, and the card wraps its buttons under the headline.

### Visual rules

- One accent use per region: the quick slot marker and the card border. Buttons stay neutral except **Quickload**.
- Secondary text uses the theme's `dim` token. No italics, no bracketed text like `[Bosses]` or `(quickload)`.
- Only problems get colour (`warn`, `bad`).
- 8 px grid, `item_spacing = (8, 6)`, 26 px table rows.
- Every icon button has a tooltip and an accessibility label. The marker is never the only signal: its tooltip, the details panel and the card all say it is the quick slot.
- Icons are painted with `egui::Painter` in a new `saveui/src/icons.rs` (folder-plus, flame, gear, refresh, warning, more, the per-game markers), not emoji, which render differently on Linux and Windows. The window's fonts are the two compiled into it (Ubuntu-Light, and Hack for monospace text), so a symbol typed into text that they lack, such as `✕`, `→`, `▾` or `⚠`, shows as an empty box. The `✕`, `▾`, `▴`, `⋯` and `⚠` in this document stand for painted glyphs, and text in the window uses words where this document has an arrow. A test (`saveui/src/app/glyph_tests.rs`) fails on a character the fonts can't draw.

## Checkpoint card

The one prominent element. It answers "where will F9 put me back?".

- **Eyebrow**: the game's marker + "QUICKLOAD RESTORES".
- **Headline**: the quick slot's label; unlabelled, its kind and time ("Quicksave · 14:21"). Clicking it selects the row and scrolls the table to it, switching to All snapshots and enabling its kind if a filter hides it.
- **Meta line**: kind · time · folder · location.
- **Stepper**: ‹ Older · *n of N* · Newer › · ⤒ Newest. It steps through quicksaves in time order (as `quick::resolve_selection` does), never in table order. Unavailable directions are disabled.
- **Attempt counter**: "attempt 18", dim. See [Attempt count](#attempt-count). Hidden when 0; a Settings switch hides it entirely.
- **Buttons**: large Quicksave and Quickload, each with a keycap showing the *configured* key, drawn only when the hotkeys route to this game.
- **Hint**: "Quit to the title screen before Quickload, then Continue", shown only while the game runs; dismissible.
- **Feedback**: the border lights in the accent while the game runs and flashes when a quickload or quicksave lands, including ones from the hotkeys or tray.
- **Empty**: no quick slot → "No quicksave yet. Press F5 in game to make one." and Quickload disabled.
- **Game art**: see [Game art](#game-art).

The card shows the quick slot only after the core confirms it (see [Changing the quick slot](#changing-the-quick-slot)).

## Snapshot table

### Rows and the marker

Each row has columns, not one concatenated string. The **marker gutter** (20 px) holds the quick slot marker or a warning glyph. The quick slot row also gets a 2 px accent bar on its left edge.

The **marker** is the game's rest-point symbol, painted by us: an original, simplified glyph that suggests the game's rest point. It is **not** copied or traced from the game's art. Default for any game without its own glyph: a flame.

| Game | Glyph idea |
| --- | --- |
| Dark Souls Remastered, II, II SotFS, III | flame on a coiled stem (bonfire) |
| Elden Ring, Nightreign | a small radiant point of light (grace) |
| Sekiro | a small carved idol silhouette |
| Lies of P | a lamp/lantern |
| Armored Core VI | a simple checkpoint diamond |
| anything else | flame |

Hovering any other complete snapshot's gutter shows a faint outline of the marker; clicking it makes that snapshot the quick slot (Gemini's one-click idea).

### Sorting

- Click a header to sort; click again to reverse. Only the active header shows ▲/▼.
- First click: **When** newest first; **Attempts** and **Size** largest first; text columns A→Z.
- **Label**: case-insensitive natural order ("Attempt 2" before "Attempt 10"). Unlabelled rows last in both directions.
- **Kind**: manual → quick → auto → safety → incomplete.
- **Folder**: the user's folder order, Unfiled last.
- **Location**: case-insensitive, none last.
- **When**: parsed `created_at`, falling back to the timestamp in the snapshot ID.
- Ties break on When (newest first), then snapshot ID, so rows never shuffle between frames.
- Selection and scroll position follow the selected snapshot ID through a re-sort.
- **Persistence: per game**, in `config.toml` `[app.snapshot_sort]`, e.g. `elden-ring = "label.asc"`. Missing or unknown values mean `when.desc`. Saved when the user changes it, independent of the Settings draft. The Trash view has its own sort (deleted, newest first) that isn't saved. See ADR 0002.
- The quick slot isn't pinned to the top; the card's headline is how you find it.

### Filtering

- **Kinds ▾** popover: Manual, Quick, Auto, Safety checkboxes. Safety off by default, with one line explaining what safety snapshots are. The button names the selection ("All kinds", "3 of 4 kinds"). The choice is **saved** (today it resets every launch). Incomplete snapshots are always shown, as today.
- **Filter field** (Ctrl+F): case-insensitive substring over label, folder, location, kind and date. Esc clears. The table footer says "Showing 4 of 12 · Clear filter". Navigator counts stay unfiltered.

## Snapshot actions

### Context menu

Opened by right-clicking a row, clicking the row's hover `⋯`, the details panel's `⋯`, or Shift+F10 / the Menu key on the selected row. Right-click selects the row first. All entry points emit the same `SnapshotAction` enum, handled in one place after the table is drawn.

```
 ✦ Make quick slot                    Enter     (checked + disabled "Quick slot" when it already is)
   Restore…                           Ctrl+R
 ──────────────────────────────────────────
   Rename                             F2
   Move to                          ▸ Unfiled / each folder (current one checked) / ─ / New folder…
   Set location…                      L
   Reset attempts
   Copy a character from this…                (games with Characters only)
 ──────────────────────────────────────────
   Copy snapshot ID
   Show in file manager
 ──────────────────────────────────────────
   Delete                             Del       (red; tooltip "Move to Trash")
```

- Incomplete or unreadable snapshots: only Copy snapshot ID, Show in file manager and Delete are enabled; the rest are disabled with a tooltip.
- While a job that writes is running, writing actions are disabled with the tooltip "Wait for the current operation to finish".
- Multi-select (Ctrl/Shift-click, Ctrl+A): Move to, Set location, Delete and Copy IDs apply to all; the others are disabled.

### Changing the quick slot

`Job::SelectQuick(QuickSelection::Snapshot(id))`. The marker, card and toast change **only after the job succeeds**, never optimistically: hotkeys, the tray and the CLI can change the quick slot concurrently, and showing an unconfirmed target is the one lie this UI must not tell. While pending, the clicked row's gutter shows a small spinner. Toast: *Quickload now restores "Margit, fog gate"*. Any complete snapshot can be the quick slot, as today.

### Rename (label)

Inline in the Label cell: F2, double-click the label, or the menu. The text starts selected. Enter or clicking elsewhere saves (`Job::Label`); Esc cancels. An empty label clears it. The first time in a session someone labels a quick, auto or safety snapshot, the toast adds *Labelled snapshots are kept until you delete them*.

### Move to folder

Submenu with the current folder checked. Choosing sends `Organize::Move`. Toast: *Moved to Any% · Undo*. **New folder…** opens the new-folder dialog titled "New folder for 1 snapshot"; confirming creates the folder and moves the snapshot (`move_snapshot` already ensures the folder).

### Delete

No confirmation. The snapshot goes to the Trash and a toast offers **Undo** (8 s; Ctrl+Z while it's visible). Multi-select: *Moved 4 snapshots to Trash · Undo*.

**Deleting the quick slot**: the core falls back to the newest remaining quicksave (`quick::clear_if_current`). After the job, the toast names the result: *Moved to Trash. Quickload now restores Quicksave · 14:32 · Undo*, or *… No quick slot left · Undo*, in which case the card shows its empty state. **Undo** sends `RestoreFromTrash` **then** `SelectQuick(Snapshot(id))`, because restoring from the trash doesn't restore the quick slot.

### Restore

A dialog (today's `restore_section`, moved into `egui::Modal` with the same logic): target save path, file-by-file plan, safety snapshot note, Steam Cloud / account / running-game warnings, the title-screen checkbox, the replacement confirmation, Restore. Enter never confirms it. Changing the Steam account invalidates the plan.

## Folders

### New folder

Entry points: the folder-plus icon on the navigator's **Folders** heading (always visible), the table toolbar when inside a folder, **Move to ▸ New folder…**, and Ctrl+Shift+N. Today's inline name field and **Add folder** button are removed.

The dialog (`egui::Modal`, ~360 px): one name field, focused on open; Cancel and Create. Enter confirms, Esc or a backdrop click cancels. Validation runs every frame with the core's own rules, so the dialog and the core can't disagree:

| Input | Result |
| --- | --- |
| empty or whitespace | Create disabled, no message (no error before typing) |
| invalid per `folders::normalize_name` (slashes, control characters, leading dot) | Create disabled, the core's message in `warn` |
| longer than 64 characters | a counter appears from 48 (`52 / 64`), turns `warn` past 64, Create disabled |
| same name as an existing folder per `folders::same_name` (case and space insensitive) | not an error: the line says *"Bosses" already exists* and the button becomes **Open "Bosses"** (from Move to: **Move to "Bosses"**) |
| "All", "Unfiled", "Trash" | allowed (the views aren't folders); a dim hint says it will show as a folder |

On success: `Organize(CreateFolder)`, refresh, select the new folder (using the canonical name the core returns), toast *Created "Bosses"*. On failure the dialog stays open with the draft and the error.

### Rename and remove folder

Right-click a folder in the navigator, or its `⋯` in the table toolbar.

- **Rename…** uses the same dialog, prefilled and selected. A case-only change is a rename. Renaming onto another folder's name says *Merges into "Bosses" (12 snapshots)* and the button reads **Merge**, making today's silent merge explicit.
- **Remove…** confirms: *Remove "Co-op"? Its 4 snapshots stay, unfiled.* The toast offers Undo (recreate and move the members back). Afterwards the navigator selects All snapshots.

## Location

An optional, free-text **location** on each snapshot ("Altus Plateau", "Stormveil Castle"), independent of its folder, so all snapshots in one place can be found whatever folder they're in.

- Stored in snapshot metadata as `location: Option<String>`, next to `label` and `folder`. Old snapshots read as none.
- Set from the context menu (**Set location…**, L) or the details panel: a small dialog with one field and suggestions from the locations already used for this game. Empty clears it. Multi-select sets it on all selected snapshots.
- Names are trimmed and compared case-insensitively for grouping; the first spelling used is the one shown.
- The navigator's **Locations** section lists each location in use with its count; selecting one shows every snapshot there across folders (like All snapshots, filtered). Right-click → Rename… renames it on every snapshot of that game.
- A **Location** column in the table, sortable and searchable.
- New manual snapshots made from the **Back up** popover can set a location.
- Locations don't protect a snapshot from retention (labels and folders do). The Set location dialog says so for quick, auto and safety snapshots.

**Detected locations** (later): where the core can read a location from the save, a new snapshot gets it automatically, stored with `location_source = "detected"`. A detected location never overwrites one the player typed, and any failed sanity check means no location rather than a wrong one. Elden Ring first, in two steps (see [`research/elden-ring-save-location.md`](research/elden-ring-save-location.md)):

1. The map ID at a fixed offset in the profile summary Bonfire already reads, named with a small area table (legacy dungeons by name, open world coarse). First check on a real save whether the summary field after it is a place-name ID, which would give names directly.
2. The last rested Site of Grace, which needs a validated walk of the slot data and our own entity-ID → name table (never copied from tools whose licence forbids it).

The character is the slot whose data or play time changed since the previous snapshot. DS3 and Sekiro can follow later.

## Attempt count

How many times a snapshot has been quickloaded. Shown on the checkpoint card for the quick slot ("attempt 18"), in the details panel, and as a sortable table column.

- **Counted**: each *successful* quickload adds one to the snapshot it restored, whatever started it (hotkey, card button, tray, CLI). A failed or cancelled quickload doesn't count. A full **Restore…** doesn't count.
- **Stored** in the snapshot's metadata as `attempts: u32` (default 0), written by the core as part of the quickload, so it survives restarts and switching the quick slot away and back. See ADR 0003.
- A new quicksave is a new snapshot, so it starts at 0; pointing the quick slot back at an older checkpoint shows that checkpoint's own count.
- It travels with the snapshot into and out of the Trash.
- **Reset attempts** in the context menu sets it to 0 (with Undo).
- The card shows "attempt *n*" where *n* is the count *after* the most recent quickload, so the first retry reads "attempt 1".

## Game art

The checkpoint card can show the game's Steam library hero art behind it, like the Steam library page.

- Only art the player's own Steam client has already cached locally is used. Nothing is downloaded and nothing is bundled. Lookup details (paths on Windows, Linux and Flatpak; old and new cache layouts; custom grid art) come from the Steam art research and go in that issue.
- The image is cropped to the right side of the card, under a gradient scrim from the theme's panel colour so the headline and buttons stay readable in every theme (checked against the theme contrast tests).
- Loaded once per game as an egui texture, off the UI thread.
- A Settings switch **Show game art** (on by default). No art found, or the switch off: the plain card.

## Keyboard

Active when no text field is focused and no dialog is open.

| Key | Action |
| --- | --- |
| ↑ ↓, Home End, PgUp PgDn | move selection (Shift extends) |
| Enter | make the selected snapshot the quick slot |
| Ctrl+R | Restore… |
| F2 | rename |
| M | Move to (opens the submenu at the row) |
| L | Set location… |
| Del | delete to Trash |
| Ctrl+Z | undo the visible toast's action |
| Space | toggle the details panel |
| Esc | close details → clear selection → clear filter |
| Ctrl+F | focus the filter |
| Ctrl+B | Back up with label |
| Ctrl+Shift+N | New folder |
| Alt+← / Alt+→ | older / newer quick slot |
| Ctrl+1…9 | switch game |
| Ctrl+, | Settings |
| Ctrl+` | Activity drawer |

The app never binds the configured quicksave/quickload keys locally; the global hotkeys own them.

## Other changes

- **Back up** split button: a click makes a manual snapshot at once, into the folder in view; the ▾ half (or Ctrl+B) opens a popover with Label, Folder and Location.
- **Trash** uses the same table: Label, Kind, Deleted, Expires, Size; menu Restore from Trash / Delete for good… (dialog); toolbar Empty trash… (dialog). A deleted snapshot that was the quick slot shows a ghost marker.
- **Empty states** that say what to do: no games (Bonfire looks in your Steam libraries; Refresh; Set Steam folder…), no save folder, no snapshots ("You can rest here a while. Press F5 in game to make your first quicksave."), empty folder, empty location, filter with no matches, empty Trash.
- **Characters** keeps its behaviour; a snapshot's **Copy a character from this…** opens it with that snapshot as the source.
- The top bar is removed. The subtitle stays in the window title; the tagline moves to empty states and Settings' About line.

## Where everything went

| Today | After |
| --- | --- |
| Top bar heading, subtitle, tagline | wordmark in navigator; window title; empty states and About |
| Refresh, Settings / Back | navigator footer icons; Settings closes with Esc or ✕ |
| Hotkey summary | status bar pill |
| Game badges (running, hotkeys blocked, hotkey target, auto-backup) | navigator glyphs with the same tooltips; chips in the game header |
| Steam account combo, save path | game header line; `⋯` game menu |
| Quicksave, Quickload, Older, Newer, Newest, "Quickload restores …" | checkpoint card |
| Auto-backup / Hotkey target checkboxes | game header chips |
| Backup label field + Back up now | **+ Back up** split button |
| Kind checkboxes | **Kinds ▾** popover (saved) |
| Folder tabs All / Unfiled / folders / Trash | navigator |
| New folder field + Add folder | new-folder icon → dialog |
| Rename folder / Remove folder | folder context menu → dialogs |
| Details: label field + Save label | inline rename |
| Details: Folder combo | Move to submenu |
| Use for quickload, Delete | context menu, gutter click, keys, details panel |
| Preview restore + inline plan | Restore dialog |
| Trash two-column view, Empty trash, Delete forever | Trash table + dialogs |
| Characters tab | unchanged, plus an entry from the snapshot menu |
| Activity panel, status text, error line | status bar, Activity drawer, error toasts |

## Implementation notes

- **Split `app.rs` first** (pure move, no behaviour change) into modules such as `ui/navigator.rs`, `ui/checkpoint.rs`, `ui/table.rs`, `ui/details.rs`, `ui/dialogs.rs`, `ui/status.rs`, `ui/settings.rs`, `ui/trash.rs`, `ui/characters.rs`, so later changes stay reviewable.
- **Panel order** matters in egui: status bar, Activity drawer, navigator, details panel, then the central panel.
- **One `Dialog` enum** on the app (`NewFolder`, `RenameFolder`, `RemoveFolder`, `SetLocation`, `Restore`, `DeleteForever`, `EmptyTrash`, `BackUp`) replaces today's `new_folder`, `folder_rename`, `confirm_forever`, `backup_label` and inline preview fields. Drafts live in the enum, not in the draw closure.
- **Context menu from the keyboard or `⋯`** needs `egui::Popup` anchored to the row instead of `Response::context_menu`; share one `fn snapshot_menu(ui, target) -> Option<SnapshotAction>` across all entry points.
- **Toasts** are ~100 lines of our own (`Area` + `Vec<Toast>` + `request_repaint_after`); third-party toast crates lag egui releases.
- **Undo** maps onto existing jobs: `RestoreFromTrash` (+ `SelectQuick` when it was the quick slot), `Organize::Move` back, `Label` with the old value, recreate folder + moves, set location back, set attempts back.
- **Stale results**: tag list, details and plan jobs with a generation (game, account, backup root) and drop stale completions.
- **Verification on demand**: `select_snapshot` stops starting a Details job on every click; the details panel requests it when it opens.
- **Row hit-testing**: interactive children (gutter marker, `⋯`) are handled before the row's own click so they don't double-fire.

## Bugs found while designing

Fix these before the redesign relies on recovering from a bad quick slot:

- **A corrupt quick slot file blocks every selection.** `quick::resolve_selection` reads the current quick slot before looking at the selection, so with an unreadable `quick.json` even `Snapshot(id)` and `Newest` fail, although the error message tells the player to select a quicksave to fix it. Only Older/Newer need the current quick slot.
- **A corrupt quick slot file hides every snapshot.** `Job::Snapshots` fails as a whole when `quick_slots` fails, so the window shows no snapshots, folders or trash, and the player can't reach a row to pick a new quick slot. `quick_slots` should report the problem in its result instead of failing.
- **Every row click hashes the whole archive.** `select_snapshot` starts a Details job that SHA-256-hashes `payload.zip` each time the selection changes. Covered by "verification on demand" above.

## Delivery order

0. Fix the two quick slot bugs above.
1. Split `app.rs` into UI modules.
2. `icons.rs` painted glyphs.
3. `SnapshotAction` enum and one dispatcher; route today's details buttons through it.
4. Snapshot table with columns and the quick slot marker (drops `(quickload)`).
5. Sorting, saved per game; Kinds popover, saved.
6. Snapshot context menu (right-click, `⋯`, Shift+F10), Move to submenu.
7. Inline rename and table keyboard shortcuts.
8. Toasts with Undo, including deleting the quick slot.
9. `Dialog` enum; new-folder, rename-folder and remove-folder dialogs.
10. Navigator: folders under the selected game, one-line game rows, footer; remove the top bar and folder tabs.
11. Checkpoint card (without art or attempts).
12. Game header chips and `⋯` game menu.
13. Details panel on selection, verification on demand, Restore dialog.
14. Status bar, hotkey pill, Activity drawer.
15. Back up split button.
16. Trash on the shared table.
17. Location: core field, Set location dialog, column, navigator section.
18. Attempt count: core field and increment, card, column, reset.
19. Game art on the checkpoint card.
20. Per-game marker glyphs.
21. Empty states.
22. Settings sections, Save/Revert bar, hotkey recorder.
23. Detected locations, Elden Ring: check the save fields on real saves, then the map area, then the last Site of Grace.
