//! The snapshot table: one row per snapshot, in columns, with the quick slot
//! marker in a gutter on the left and day separators between days.
//!
//! The pieces later changes build on:
//! - [`Row`] and [`rows`]: the row model, sorted by a [`Sort`]. The window
//!   keeps its rows in a [`RowCache`], which filters and sorts them only
//!   when the snapshots, the filters or the sort change.
//! - [`Column`] and [`Layout`]: which columns show and where they are, shared
//!   by the header and every row so they line up.
//! - [`TableEvent`]: what the user did. Row actions are [`SnapshotAction`]s
//!   for the one dispatcher; selection is separate.
//! - [`QuickSlotChange`]: the quick slot change in flight. The marker only
//!   moves when the core confirms it.
//! - Each row's menu ([`snapshot_menu`]), opened by right-click, the hover
//!   `⋯`, or Shift+F10 / the Menu key on the selected row.
//! - Multi-selection (Ctrl-click, Shift-click) and the label edited in its
//!   cell ([`InlineRename`]); the keys themselves are read by the window.

use super::{
    FolderView, KindFilter,
    format::{kind_name, kind_title, when as absolute_when},
    selection::InlineRename,
    snapshot_list::SnapshotList,
    snapshot_menu::{self, MenuContext, MenuTarget, move_menu, snapshot_menu},
    snapshots::SnapshotAction,
};
use crate::{
    icons::{self, Icon, Tone},
    theme::{self, Tokens},
};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use eframe::egui::{
    self, Align2, Color32, Id, Popup, PopupAnchor, Rangef, Rect, RectAlign, Role, Sense,
    SetOpenCommand, Spinner, Ui, WidgetInfo, pos2,
    text::{CCursorRange, LayoutJob, TextWrapping},
    vec2,
};
use savecore::{
    folders::same_name as same_folder_name,
    snapshot::SnapshotKind,
    types::{FolderInfo, QuickSelection, SnapshotSummary, SnapshotWarning, TrashEntry},
};
use std::{cmp::Ordering, collections::HashSet, rc::Rc};

/// Every row, separators included, is this tall.
pub(super) const ROW_HEIGHT: f32 = 26.0;
const HEADER_HEIGHT: f32 = 22.0;
/// The marker gutter on the left of each row.
const GUTTER: f32 = 20.0;
const MARKER: f32 = 14.0;
/// The quick slot row's accent bar.
const ACCENT_BAR: f32 = 2.0;
/// Space between columns.
const GAP: f32 = 8.0;
/// The hover `⋯` at the right end of a row.
const MORE_BUTTON: f32 = 22.0;
/// Columns are dropped (see [`Column::drop_order`]) rather than squeezing the
/// label below this.
const MIN_LABEL: f32 = 140.0;

pub(super) const QUICK_SLOT_TOOLTIP: &str = "Quick slot: Quickload restores this";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Column {
    Label,
    Kind,
    Folder,
    Location,
    When,
    Attempts,
    Size,
    Deleted,
    Expires,
}

impl Column {
    fn title(self) -> &'static str {
        match self {
            Column::Label => "Label",
            Column::Kind => "Kind",
            Column::Folder => "Folder",
            Column::Location => "Location",
            Column::When => "When",
            Column::Attempts => "Attempts",
            Column::Size => "Size",
            Column::Deleted => "Deleted",
            Column::Expires => "Expires",
        }
    }

    /// Fixed width in points; the label takes what's left.
    fn width(self) -> Option<f32> {
        match self {
            Column::Label => None,
            Column::Kind => Some(72.0),
            Column::Folder => Some(120.0),
            Column::Location => Some(120.0),
            Column::When => Some(112.0),
            Column::Attempts => Some(68.0),
            Column::Size => Some(64.0),
            Column::Deleted => Some(112.0),
            Column::Expires => Some(88.0),
        }
    }

    fn right_aligned(self) -> bool {
        matches!(self, Column::Attempts | Column::Size)
    }

    /// Narrow tables drop columns in this order, lowest first. `None` stays.
    /// Location goes before Folder: where a snapshot was filed says more
    /// about it in a view that spans folders.
    fn drop_order(self) -> Option<u8> {
        match self {
            Column::Size => Some(0),
            Column::Attempts => Some(1),
            Column::Location | Column::Expires => Some(2),
            Column::Folder => Some(3),
            _ => None,
        }
    }

    /// Direction on first click: newest/largest first for When, Deleted,
    /// Attempts and Size; soonest first for Expires; A→Z (or meaning/folder
    /// order) for text columns.
    fn default_descending(self) -> bool {
        matches!(
            self,
            Column::When | Column::Deleted | Column::Attempts | Column::Size
        )
    }

    fn from_config_name(name: &str) -> Option<Self> {
        match name {
            "label" => Some(Column::Label),
            "kind" => Some(Column::Kind),
            "folder" => Some(Column::Folder),
            "location" => Some(Column::Location),
            "when" => Some(Column::When),
            "attempts" => Some(Column::Attempts),
            "size" => Some(Column::Size),
            _ => None,
        }
    }
}

/// The columns a view shows, in order. Folder only where rows can come from
/// several folders.
pub(super) fn columns(show_folder: bool) -> Vec<Column> {
    let mut columns = vec![Column::Label, Column::Kind];
    if show_folder {
        columns.push(Column::Folder);
    }
    columns.extend([
        Column::Location,
        Column::When,
        Column::Attempts,
        Column::Size,
    ]);
    columns
}

/// The columns the Trash view shows, in order.
pub(super) fn trash_columns() -> Vec<Column> {
    vec![
        Column::Label,
        Column::Kind,
        Column::Deleted,
        Column::Expires,
        Column::Size,
    ]
}

/// How rows are ordered. Only the active column shows an arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sort {
    pub column: Column,
    pub descending: bool,
}

impl Default for Sort {
    /// Newest first.
    fn default() -> Self {
        Self {
            column: Column::When,
            descending: true,
        }
    }
}

impl Sort {
    /// Deleted, newest first (the Trash view's unsaved default).
    pub fn trash_default() -> Self {
        Self {
            column: Column::Deleted,
            descending: true,
        }
    }

    pub fn default_for(column: Column) -> Self {
        Self {
            column,
            descending: column.default_descending(),
        }
    }

    /// Clicking the active column reverses it; clicking another switches to
    /// that column's default direction.
    pub fn toggle(self, column: Column) -> Self {
        if self.column == column {
            Self {
                column,
                descending: !self.descending,
            }
        } else {
            Self::default_for(column)
        }
    }

    /// Parses `<column>.<asc|desc>` from `[app.snapshot_sort]`, falling back
    /// to `when.desc` for any missing or unknown value.
    pub fn from_config(value: &str) -> Self {
        let Some((column, dir)) = value.trim().split_once('.') else {
            return Self::default();
        };
        let Some(column) = Column::from_config_name(column) else {
            return Self::default();
        };
        let descending = match dir {
            "asc" => false,
            "desc" => true,
            _ => return Self::default(),
        };
        Self { column, descending }
    }

    pub fn as_config(self) -> &'static str {
        match (self.column, self.descending) {
            (Column::Label, false) => "label.asc",
            (Column::Label, true) => "label.desc",
            (Column::Kind, false) => "kind.asc",
            (Column::Kind, true) => "kind.desc",
            (Column::Folder, false) => "folder.asc",
            (Column::Folder, true) => "folder.desc",
            (Column::Location, false) => "location.asc",
            (Column::Location, true) => "location.desc",
            (Column::When, false) => "when.asc",
            (Column::When, true) => "when.desc",
            (Column::Attempts, false) => "attempts.asc",
            (Column::Attempts, true) => "attempts.desc",
            (Column::Size, false) => "size.asc",
            (Column::Size, true) => "size.desc",
            // Trash sorts aren't persisted to config.
            (Column::Deleted | Column::Expires, _) => "when.desc",
        }
    }

    /// Day separators only make sense when rows are in time order.
    fn separates_days(self) -> bool {
        matches!(self.column, Column::When | Column::Deleted)
    }

    pub fn compare(self, folder_order: &[FolderInfo], a: &Row, b: &Row) -> Ordering {
        compare_rows(self, folder_order, a, b)
    }
}

fn clean_label(snapshot: &SnapshotSummary) -> Option<&str> {
    snapshot
        .label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
}

fn clean_location(snapshot: &SnapshotSummary) -> Option<&str> {
    snapshot
        .location
        .as_deref()
        .map(str::trim)
        .filter(|location| !location.is_empty())
}

fn kind_rank(kind: Option<SnapshotKind>) -> u8 {
    match kind {
        Some(SnapshotKind::Manual) => 0,
        Some(SnapshotKind::Quick) => 1,
        Some(SnapshotKind::Auto) => 2,
        Some(SnapshotKind::Safety) => 3,
        None => 4,
    }
}

fn compare_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Case-insensitive natural order ("Attempt 2" before "Attempt 10"), with no
/// integer overflow on long digit runs.
pub(super) fn compare_natural_ci(mut a: &str, mut b: &str) -> Ordering {
    loop {
        if a.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && b.as_bytes().first().is_some_and(u8::is_ascii_digit)
        {
            let a_end = a
                .bytes()
                .position(|byte| !byte.is_ascii_digit())
                .unwrap_or(a.len());
            let b_end = b
                .bytes()
                .position(|byte| !byte.is_ascii_digit())
                .unwrap_or(b.len());
            let ord = compare_digits(&a[..a_end], &b[..b_end]);
            if ord != Ordering::Equal {
                return ord;
            }
            a = &a[a_end..];
            b = &b[b_end..];
            continue;
        }
        let mut a_chars = a.chars();
        let mut b_chars = b.chars();
        match (a_chars.next(), b_chars.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                let ord = ca.to_lowercase().cmp(cb.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a = a_chars.as_str();
                b = b_chars.as_str();
            }
        }
    }
}

/// Pure comparator for snapshot table rows:
/// - Label: case-insensitive natural order; unlabelled last in both directions.
/// - Kind: manual → quick → auto → safety → incomplete.
/// - Folder: user's folder order; unfiled last in both directions.
/// - Location: case-insensitive; none last in both directions.
/// - When: creation time (or ID timestamp); unknown times last in both directions.
/// - Attempts: numeric quickload count.
/// - Size: archive size; unknown sizes last in both directions.
/// - Ties: When (newest first, unknown last), then snapshot ID.
pub(super) fn compare_rows(sort: Sort, folder_order: &[FolderInfo], a: &Row, b: &Row) -> Ordering {
    let orient = |ord: Ordering| if sort.descending { ord.reverse() } else { ord };
    let primary = match sort.column {
        Column::Label => missing_last(clean_label(a.snapshot), clean_label(b.snapshot), |a, b| {
            orient(compare_natural_ci(a, b))
        }),
        Column::Kind => orient(kind_rank(a.snapshot.kind).cmp(&kind_rank(b.snapshot.kind))),
        Column::Folder => missing_last(
            a.snapshot.folder.as_deref(),
            b.snapshot.folder.as_deref(),
            |af, bf| {
                let pos = |name: &str| {
                    folder_order
                        .iter()
                        .position(|folder| same_folder_name(&folder.name, name))
                };
                // Folders the user hasn't ordered go after those they have.
                orient(match (pos(af), pos(bf)) {
                    (None, None) => compare_natural_ci(af, bf),
                    (ia, ib) => missing_last(ia, ib, |ia, ib| ia.cmp(&ib)),
                })
            },
        ),
        Column::Location => missing_last(
            clean_location(a.snapshot),
            clean_location(b.snapshot),
            |a, b| orient(compare_natural_ci(a, b)),
        ),
        Column::When => missing_last(a.time, b.time, |a, b| orient(a.cmp(&b))),
        Column::Attempts => orient(a.snapshot.attempts.cmp(&b.snapshot.attempts)),
        Column::Size => missing_last(a.snapshot.archive_size, b.snapshot.archive_size, |a, b| {
            orient(a.cmp(&b))
        }),
        Column::Deleted => missing_last(a.deleted_at, b.deleted_at, |a, b| orient(a.cmp(&b))),
        Column::Expires => missing_last(a.expires_at, b.expires_at, |a, b| orient(a.cmp(&b))),
    };
    // Ties: most recently deleted (in Trash), then newest created (unknown
    // last), then by ID, so rows never shuffle.
    primary
        .then_with(|| missing_last(a.deleted_at, b.deleted_at, |a, b| b.cmp(&a)))
        .then_with(|| missing_last(a.time, b.time, |a, b| b.cmp(&a)))
        .then_with(|| b.snapshot.id.cmp(&a.snapshot.id))
}

/// Orders two values that may be missing: present ones by `cmp`, and missing
/// ones after them whichever way `cmp` sorts.
fn missing_last<T>(a: Option<T>, b: Option<T>, cmp: impl FnOnce(T, T) -> Ordering) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => cmp(a, b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// What the marker gutter shows for a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Marker {
    /// The confirmed quick slot.
    QuickSlot,
    /// Being made the quick slot: a spinner.
    Pending,
    /// Can be made the quick slot: a faint marker on hover.
    Available,
    /// Could be, but another change is still in flight.
    Waiting,
    /// Incomplete or unreadable: a warning glyph. Can't be the quick slot.
    Incomplete,
    /// Was the quick slot when deleted: a dimmed marker in the Trash.
    GhostQuickSlot,
    /// Complete snapshot in a view where the quick slot can't be changed.
    None,
}

/// The quick slot as the core last confirmed it, and the change in flight.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct QuickSlotState<'a> {
    pub current: Option<&'a str>,
    pub pending: Option<&'a str>,
}

impl QuickSlotState<'_> {
    fn marker(&self, snapshot: &SnapshotSummary) -> Marker {
        if !is_complete(snapshot) {
            Marker::Incomplete
        } else if self.current == Some(snapshot.id.as_str()) {
            Marker::QuickSlot
        } else if self.pending == Some(snapshot.id.as_str()) {
            Marker::Pending
        } else if self.pending.is_some() {
            Marker::Waiting
        } else {
            Marker::Available
        }
    }
}

/// A snapshot that can be restored and be the quick slot.
fn is_complete(snapshot: &SnapshotSummary) -> bool {
    snapshot.kind.is_some() && snapshot.warnings.is_empty()
}

/// The quick slot change the window asked for and the core hasn't answered:
/// a row's marker or the checkpoint card's stepper. One at a time.
#[derive(Debug, Default)]
pub(super) struct QuickSlotChange {
    pending: Option<(String, QuickSelection)>,
}

impl QuickSlotChange {
    /// Starts tracking a change. Refused (false) while another is in flight,
    /// so answers can't arrive out of order.
    pub fn start(&mut self, game: &str, selection: QuickSelection) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some((game.to_owned(), selection));
        true
    }

    /// Whether a change to `game`'s quick slot is in flight.
    pub fn busy(&self, game: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(pending_game, _)| pending_game == game)
    }

    /// The snapshot of `game` being made the quick slot, when the change
    /// names one (not Older, Newer or Newest).
    pub fn pending(&self, game: &str) -> Option<&str> {
        match &self.pending {
            Some((pending_game, QuickSelection::Snapshot(id))) if pending_game == game => Some(id),
            _ => None,
        }
    }

    /// A `SelectQuick` job for `game` finished, whether or not it worked.
    pub fn finish(&mut self, game: &str, selection: &QuickSelection) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(pending_game, pending)| pending_game == game && pending == selection)
        {
            self.pending = None;
        }
    }
}

/// One row of the table.
#[derive(Debug, Clone)]
pub(super) struct Row<'a> {
    pub snapshot: &'a SnapshotSummary,
    /// When it was made, from its metadata or else its ID.
    pub time: Option<DateTime<Utc>>,
    /// The local day the row comes under for the day separators (see
    /// [`row_day`]).
    pub day: Option<NaiveDate>,
    pub marker: Marker,
    /// When it was moved to the Trash (Trash view only).
    pub deleted_at: Option<DateTime<Utc>>,
    /// When it will be deleted for good (Trash view only; `None` if never or unknown).
    pub expires_at: Option<DateTime<Utc>>,
}

/// The local day a row comes under: the day it was deleted when the Trash
/// is sorted by Deleted, otherwise the day it was made.
fn row_day(
    sort: Sort,
    time: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
) -> Option<NaiveDate> {
    let at = match sort.column {
        Column::Deleted => deleted_at,
        _ => time,
    };
    at.map(|at| at.with_timezone(&Local).date_naive())
}

/// A live snapshot's row, with `marker` still to be set.
fn live_row(snapshot: &SnapshotSummary, sort: Sort) -> Row<'_> {
    let time = created(snapshot);
    Row {
        snapshot,
        time,
        day: row_day(sort, time, None),
        marker: Marker::None,
        deleted_at: None,
        expires_at: None,
    }
}

/// The rows for `snapshots`, in `sort` order. The window's own rows come
/// from a [`RowCache`], which sorts the same way.
#[cfg(test)]
pub(super) fn rows<'a>(
    snapshots: &'a [SnapshotSummary],
    quick: QuickSlotState<'_>,
    sort: Sort,
    folder_order: &[FolderInfo],
) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = snapshots
        .iter()
        .map(|snapshot| Row {
            marker: quick.marker(snapshot),
            ..live_row(snapshot, sort)
        })
        .collect();
    rows.sort_by(|a, b| sort.compare(folder_order, a, b));
    rows
}

/// What the snapshot table's rows are made from: the snapshots, which of
/// them the window shows and in what order.
#[derive(Clone, Copy)]
pub(super) struct RowsInput<'a> {
    pub snapshots: &'a SnapshotList,
    pub kinds: KindFilter,
    pub view: &'a FolderView,
    /// The text filter as typed.
    pub text: &'a str,
    pub sort: Sort,
    /// The game's folders, in the order the Folder column sorts by.
    pub folders: &'a [FolderInfo],
    /// The text filter names days relative to today ("yesterday"), and
    /// times are shown and grouped by day in local time.
    pub now: DateTime<Local>,
}

/// Everything [`RowCache`] built its rows from. When any of it differs, the
/// rows are built again.
#[derive(Debug, Clone, PartialEq)]
struct RowsKey {
    snapshots: u64,
    kinds: KindFilter,
    view: FolderView,
    text: String,
    sort: Sort,
    folders: Vec<String>,
    today: NaiveDate,
    /// Local times change with the time zone.
    utc_offset: i32,
}

impl RowsKey {
    fn new(input: &RowsInput) -> Self {
        // Every field, with no `..`: an input added to `RowsInput` doesn't
        // compile until it is part of the key.
        let RowsInput {
            snapshots,
            kinds,
            view,
            text,
            sort,
            folders,
            now,
        } = *input;
        Self {
            snapshots: snapshots.generation(),
            kinds,
            view: view.clone(),
            text: text.to_owned(),
            sort,
            folders: folders.iter().map(|folder| folder.name.clone()).collect(),
            today: now.date_naive(),
            utc_offset: now.offset().local_minus_utc(),
        }
    }
}

/// A row of [`RowCache`]: where its snapshot is in the list, and the times
/// worked out from it.
#[derive(Debug, Clone)]
struct CachedRow {
    index: usize,
    time: Option<DateTime<Utc>>,
    day: Option<NaiveDate>,
}

/// The snapshot table's rows, filtered and sorted once and kept until
/// anything they're made from changes ([`RowsInput`]), instead of every
/// frame. Markers aren't kept: they follow the quick slot each frame.
#[derive(Default)]
pub(super) struct RowCache {
    key: Option<RowsKey>,
    rows: Vec<CachedRow>,
    /// The rows' snapshot IDs, in table order.
    ids: Rc<[String]>,
    /// How many snapshots the kind filter and the view show, before the
    /// text filter.
    in_view: usize,
}

impl RowCache {
    /// Builds the rows again if anything in `input` changed since.
    pub fn update(&mut self, input: RowsInput<'_>) -> &Self {
        let key = RowsKey::new(&input);
        if self.key.as_ref() != Some(&key) {
            self.build(input);
            self.key = Some(key);
        }
        self
    }

    fn build(&mut self, input: RowsInput<'_>) {
        let RowsInput {
            snapshots,
            kinds,
            view,
            text,
            sort,
            folders,
            now,
        } = input;
        let mut in_view = 0;
        let text_active = !text.trim().is_empty();
        let now = now.naive_local();
        let mut rows: Vec<(usize, Row)> = snapshots
            .iter()
            .enumerate()
            .filter(|(_, snapshot)| kinds.shows(snapshot) && view.shows(snapshot))
            .inspect(|_| in_view += 1)
            .map(|(index, snapshot)| (index, live_row(snapshot, sort)))
            .filter(|(_, row)| {
                !text_active
                    || matches_text_filter(
                        row.snapshot,
                        row.time.map(|at| at.with_timezone(&Local).naive_local()),
                        now,
                        text,
                    )
            })
            .collect();
        rows.sort_by(|(_, a), (_, b)| sort.compare(folders, a, b));
        self.ids = rows
            .iter()
            .map(|(_, row)| row.snapshot.id.clone())
            .collect();
        self.rows = rows
            .into_iter()
            .map(|(index, row)| CachedRow {
                index,
                time: row.time,
                day: row.day,
            })
            .collect();
        self.in_view = in_view;
    }

    /// The rows' snapshot IDs, in table order.
    pub fn ids(&self) -> Rc<[String]> {
        self.ids.clone()
    }

    /// How many rows the table shows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many snapshots the kind filter and the view show, before the
    /// text filter.
    pub fn in_view(&self) -> usize {
        self.in_view
    }

    /// The rows of `input`, built again first if anything changed, with
    /// their markers for `quick`.
    pub fn rows<'a>(&mut self, input: RowsInput<'a>, quick: QuickSlotState<'_>) -> Vec<Row<'a>> {
        self.update(input);
        self.rows
            .iter()
            .map(|row| {
                let snapshot = &input.snapshots[row.index];
                Row {
                    snapshot,
                    time: row.time,
                    day: row.day,
                    marker: quick.marker(snapshot),
                    deleted_at: None,
                    expires_at: None,
                }
            })
            .collect()
    }
}

fn parse_rfc3339(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// Computes when `entry` expires from the retention setting (`trash_days`),
/// falling back to the entry's own `expires_at` when settings aren't loaded.
/// `Some(0)` means never expires (`None`).
pub(super) fn trash_expires_at(
    entry: &TrashEntry,
    trash_days: Option<u32>,
) -> Option<DateTime<Utc>> {
    match trash_days {
        Some(0) => None,
        Some(days) => entry
            .trashed_at
            .as_deref()
            .and_then(parse_rfc3339)
            .map(|at| at + chrono::Duration::days(i64::from(days)))
            .or_else(|| entry.expires_at.as_deref().and_then(parse_rfc3339)),
        None => entry.expires_at.as_deref().and_then(parse_rfc3339),
    }
}

fn trash_marker(snapshot: &SnapshotSummary, ghost_quick_slots: &HashSet<String>) -> Marker {
    if !is_complete(snapshot) {
        Marker::Incomplete
    } else if ghost_quick_slots.contains(&snapshot.id) {
        Marker::GhostQuickSlot
    } else {
        Marker::None
    }
}

/// The rows for `entries` in the Trash view, in `sort` order.
pub(super) fn trash_rows<'a>(
    entries: &'a [TrashEntry],
    trash_days: Option<u32>,
    ghost_quick_slots: &HashSet<String>,
    sort: Sort,
) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = entries
        .iter()
        .map(|entry| {
            let time = created(&entry.summary);
            let deleted_at = entry.trashed_at.as_deref().and_then(parse_rfc3339);
            Row {
                snapshot: &entry.summary,
                time,
                day: row_day(sort, time, deleted_at),
                marker: trash_marker(&entry.summary, ghost_quick_slots),
                deleted_at,
                expires_at: trash_expires_at(entry, trash_days),
            }
        })
        .collect();
    rows.sort_by(|a, b| sort.compare(&[], a, b));
    rows
}

/// Local creation time of `snapshot`, from `created_at` or its ID timestamp.
pub(super) fn local_created(snapshot: &SnapshotSummary) -> Option<NaiveDateTime> {
    created(snapshot).map(|at| at.with_timezone(&Local).naive_local())
}

/// Case-insensitive substring match over label, folder, location, kind and
/// date.
pub(super) fn matches_text_filter(
    snapshot: &SnapshotSummary,
    at: Option<NaiveDateTime>,
    now: NaiveDateTime,
    query: &str,
) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let contains = |haystack: &str| haystack.to_lowercase().contains(&needle);
    if clean_label(snapshot).is_some_and(contains)
        || snapshot.folder.as_deref().is_some_and(contains)
        || clean_location(snapshot).is_some_and(contains)
        || contains(kind_name(snapshot))
        || contains(kind_title(snapshot))
    {
        return true;
    }
    match at {
        Some(at) => {
            contains(&at.format("%Y-%m-%d %H:%M:%S").to_string())
                || contains(&day_label(Some(at.date()), now.date()))
                || contains(&at.format("%-d %b %Y").to_string())
                || contains(&at.format("%-d %B %Y").to_string())
        }
        None => {
            contains(&day_label(None, now.date()))
                || snapshot.created_at.as_deref().is_some_and(contains)
        }
    }
}

/// `created_at`, falling back to the timestamp in the snapshot ID.
fn created(snapshot: &SnapshotSummary) -> Option<DateTime<Utc>> {
    snapshot
        .created_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&Utc))
        .or_else(|| {
            let name = snapshot.id.rsplit('/').next()?;
            let (stamp, _) = name.split_once('Z')?;
            NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%S%.f")
                .ok()
                .map(|at| at.and_utc())
        })
}

/// A line of the table: a day separator or a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    /// The day the rows below were made; `None` when that isn't known.
    Day(Option<NaiveDate>),
    /// An index into the rows.
    Row(usize),
}

/// The rows, with a separator before each new day when `separate` is set.
pub(super) fn lines(days: &[Option<NaiveDate>], separate: bool) -> Vec<Line> {
    let mut lines = Vec::with_capacity(days.len() + 8);
    let mut previous = None;
    for (index, &day) in days.iter().enumerate() {
        if separate && previous != Some(day) {
            lines.push(Line::Day(day));
            previous = Some(day);
        }
        lines.push(Line::Row(index));
    }
    lines
}

/// "Today", "Yesterday", "Tue 8 Dec", or with the year when it isn't this one.
pub(super) fn day_label(day: Option<NaiveDate>, today: NaiveDate) -> String {
    use chrono::Datelike;
    let Some(day) = day else {
        return "Unknown date".to_owned();
    };
    if day == today {
        "Today".to_owned()
    } else if today.pred_opt() == Some(day) {
        "Yesterday".to_owned()
    } else if day.year() == today.year() {
        day.format("%a %-d %b").to_string()
    } else {
        day.format("%a %-d %b %Y").to_string()
    }
}

/// The When cell: relative today ("just now", "5 min ago", "3 h ago"), the
/// time of day under a day separator, otherwise the date and time.
pub(super) fn when_label(at: NaiveDateTime, now: NaiveDateTime, under_separator: bool) -> String {
    use chrono::Datelike;
    if at.date() == now.date() {
        let minutes = (now - at).num_minutes();
        return if minutes < 1 {
            "just now".to_owned()
        } else if minutes < 60 {
            format!("{minutes} min ago")
        } else {
            format!("{} h ago", minutes / 60)
        };
    }
    if under_separator {
        at.format("%H:%M").to_string()
    } else if at.year() == now.year() {
        at.format("%-d %b %H:%M").to_string()
    } else {
        at.format("%-d %b %Y").to_string()
    }
}

/// What the Label column shows for a snapshot without a label, dimmed: its
/// kind and time of day, as on the checkpoint card ("Quicksave · 09:21").
/// Days other than today add the date unless a day separator above already
/// shows it.
pub(super) fn unlabelled_title(
    snapshot: &SnapshotSummary,
    at: Option<NaiveDateTime>,
    now: NaiveDateTime,
    under_separator: bool,
) -> String {
    let kind = kind_title(snapshot);
    match at {
        Some(at) if under_separator || at.date() == now.date() => {
            format!("{kind} · {}", at.format("%H:%M"))
        }
        Some(at) => format!("{kind} · {}", at.format("%-d %b %H:%M")),
        None => kind.to_owned(),
    }
}

/// The Attempts cell: blank at 0, otherwise the numeric count.
pub(super) fn attempts_label(attempts: u32) -> String {
    if attempts == 0 {
        String::new()
    } else {
        attempts.to_string()
    }
}

/// An archive size: "512 B", "48 KB", "1.2 MB".
pub(super) fn size_label(bytes: Option<u64>) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let Some(bytes) = bytes else {
        return "—".to_owned();
    };
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if size < 10.0 {
        format!("{size:.1} {}", UNITS[unit])
    } else {
        format!("{size:.0} {}", UNITS[unit])
    }
}

/// The Expires cell in the Trash table: "Never" when retention is 0, "—" when
/// unknown, "Soon" when past due, otherwise relative ("in 5 min", "in 3 h",
/// "in 1 day", "in 30 days").
pub(super) fn expires_label(
    expires_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    never_expires: bool,
) -> String {
    if never_expires {
        return "Never".to_owned();
    }
    let Some(at) = expires_at else {
        return "—".to_owned();
    };
    let secs = at.signed_duration_since(now).num_seconds();
    if secs <= 0 {
        return "Soon".to_owned();
    }
    if secs < 3600 {
        let minutes = (secs / 60).max(1);
        return format!("in {minutes} min");
    }
    if secs < 86_400 {
        let hours = secs / 3600;
        return format!("in {hours} h");
    }
    let days = (secs + 43_200) / 86_400;
    if days == 1 {
        "in 1 day".to_owned()
    } else {
        format!("in {days} days")
    }
}

/// Why a snapshot is incomplete, for its warning glyph's tooltip.
fn incomplete_reason(snapshot: &SnapshotSummary) -> String {
    let reasons: Vec<&str> = snapshot
        .warnings
        .iter()
        .map(|warning| match warning {
            SnapshotWarning::MissingMetadata => "its metadata file is missing",
            SnapshotWarning::InvalidMetadata => "its metadata can't be read",
            SnapshotWarning::UnsupportedFormatVersion => {
                "it was made by a newer version of Bonfire"
            }
            SnapshotWarning::MissingArchive => "its archive is missing",
        })
        .collect();
    let reasons = if reasons.is_empty() {
        "it can't be read".to_owned()
    } else {
        reasons.join(", ")
    };
    format!("Incomplete snapshot: {reasons}. It can't be restored or be the quick slot.")
}

/// Where each part of a row goes, shared by the header and the rows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Layout {
    pub gutter: Rangef,
    pub cells: Vec<(Column, Rangef)>,
}

impl Layout {
    /// Lays `columns` out across `x`, dropping columns a narrow table has no
    /// room for.
    pub fn new(columns: &[Column], x: Rangef) -> Self {
        let mut columns = columns.to_vec();
        let label_width = |columns: &[Column]| {
            let fixed: f32 = columns.iter().filter_map(|column| column.width()).sum();
            x.span() - GUTTER - fixed - GAP * columns.len() as f32
        };
        while label_width(&columns) < MIN_LABEL {
            let Some(drop) = columns
                .iter()
                .enumerate()
                .filter_map(|(index, column)| Some((column.drop_order()?, index)))
                .min()
            else {
                break;
            };
            columns.remove(drop.1);
        }
        let label = label_width(&columns).max(0.0);
        let gutter = Rangef::new(x.min, x.min + GUTTER);
        let mut left = gutter.max;
        let cells = columns
            .into_iter()
            .map(|column| {
                let width = column.width().unwrap_or(label);
                let cell = Rangef::new(left, left + width);
                left = cell.max + GAP;
                (column, cell)
            })
            .collect();
        Self { gutter, cells }
    }
}

/// What the user did in the table.
pub(super) enum TableEvent {
    /// Clicked a row.
    Select(String),
    /// Ctrl-clicked a row: add it to the selection or take it out.
    Toggle(String),
    /// Shift-clicked a row: select every row from the anchor to it.
    Extend(String),
    /// The label editor closed: save the label unless `cancelled`.
    EndRename { cancelled: bool },
    /// Clicked a column header to change the sort.
    Sort(Sort),
    /// Asked for something to be done to a snapshot.
    Action(SnapshotAction),
}

/// The table for one view of a game's snapshots.
pub(super) struct SnapshotTable<'a> {
    /// The rows in view, already filtered and in `sort` order, with their
    /// markers ([`RowCache::rows`]).
    pub rows: &'a [Row<'a>],
    pub columns: &'a [Column],
    pub sort: Sort,
    /// The game's quick slot marker glyph.
    pub marker_icon: Icon,
    pub selected: Option<&'a str>,
    /// A snapshot to scroll into view this frame.
    pub reveal: Option<&'a str>,
    /// What every row's menu shares.
    pub menu: MenuContext<'a>,
    /// The table may take keys: no dialog is open.
    pub keys: bool,
    /// The label being edited in its cell.
    pub rename: Option<&'a mut InlineRename>,
    /// A snapshot to keep in view, scrolling as little as possible (the
    /// keyboard moved the selection to it).
    pub follow: Option<&'a str>,
    /// Open the Move to menu at the selected row (the M key).
    pub move_menu: bool,
}

/// What the user asked to do to a trashed snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TrashAction {
    Restore { id: String },
    DeleteForever { id: String },
}

/// What the user did in the Trash table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TrashTableEvent {
    /// Clicked a row.
    Select(String),
    /// Clicked a column header to change the sort.
    Sort(Sort),
    /// Asked for something to be done to a trashed snapshot.
    Action(TrashAction),
}

/// The table for a game's Trash view, sharing layout, sorting, day separators
/// and row chrome with [`SnapshotTable`].
pub(super) struct TrashTable<'a> {
    pub entries: &'a [TrashEntry],
    pub sort: Sort,
    /// Retention setting (`trash_days`): `Some(0)` means never expires.
    pub trash_days: Option<u32>,
    /// Snapshot IDs known to have been the quick slot when deleted.
    pub ghost_quick_slots: &'a HashSet<String>,
    /// The game's quick slot marker glyph (shown dimmed for a former quick slot).
    pub marker_icon: Icon,
    pub selected: Option<&'a str>,
    /// A trashed snapshot to scroll into view this frame.
    pub reveal: Option<&'a str>,
    /// A job that writes is running.
    pub writing: bool,
    /// The table may take keys: no dialog is open.
    pub keys: bool,
}

/// Whether Shift+F10 or the Menu key asks for the selected row's menu.
fn menu_key_pressed(ui: &Ui) -> bool {
    ui.input_mut(|input| {
        input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10)
            || input.consume_key(egui::Modifiers::NONE, egui::Key::Menu)
    })
}

enum TableMode<'a> {
    Live { menu: MenuContext<'a> },
    Trash { writing: bool, never_expires: bool },
}

enum AnyEvent {
    Select(String),
    Toggle(String),
    Extend(String),
    EndRename { cancelled: bool },
    Sort(Sort),
    LiveAction(SnapshotAction),
    TrashAction(TrashAction),
}

struct TableCore<'a> {
    columns: &'a [Column],
    sort: Sort,
    marker_icon: Icon,
    selected: Option<&'a str>,
    reveal: Option<&'a str>,
    keys: bool,
    /// A row to keep in view, scrolling as little as possible.
    follow: Option<&'a str>,
    /// Open the Move to menu at the selected row (the M key).
    move_menu: bool,
    scroll_id: &'static str,
    mode: TableMode<'a>,
}

impl SnapshotTable<'_> {
    pub fn show(self, ui: &mut Ui) -> Vec<TableEvent> {
        let core = TableCore {
            columns: self.columns,
            sort: self.sort,
            marker_icon: self.marker_icon,
            selected: self.selected,
            reveal: self.reveal,
            keys: self.keys,
            follow: self.follow,
            move_menu: self.move_menu,
            scroll_id: "snapshot_table",
            mode: TableMode::Live { menu: self.menu },
        };
        core.show(ui, self.rows, self.rename)
            .into_iter()
            .filter_map(|event| match event {
                AnyEvent::Select(id) => Some(TableEvent::Select(id)),
                AnyEvent::Toggle(id) => Some(TableEvent::Toggle(id)),
                AnyEvent::Extend(id) => Some(TableEvent::Extend(id)),
                AnyEvent::EndRename { cancelled } => Some(TableEvent::EndRename { cancelled }),
                AnyEvent::Sort(sort) => Some(TableEvent::Sort(sort)),
                AnyEvent::LiveAction(action) => Some(TableEvent::Action(action)),
                AnyEvent::TrashAction(_) => None,
            })
            .collect()
    }
}

impl TrashTable<'_> {
    pub fn show(self, ui: &mut Ui) -> Vec<TrashTableEvent> {
        let columns = trash_columns();
        let rows = trash_rows(
            self.entries,
            self.trash_days,
            self.ghost_quick_slots,
            self.sort,
        );
        let core = TableCore {
            columns: &columns,
            sort: self.sort,
            marker_icon: self.marker_icon,
            selected: self.selected,
            reveal: self.reveal,
            keys: self.keys,
            follow: None,
            move_menu: false,
            scroll_id: "trash_table",
            mode: TableMode::Trash {
                writing: self.writing,
                never_expires: self.trash_days == Some(0),
            },
        };
        core.show(ui, &rows, None)
            .into_iter()
            .filter_map(|event| match event {
                AnyEvent::Select(id) => Some(TrashTableEvent::Select(id)),
                AnyEvent::Sort(sort) => Some(TrashTableEvent::Sort(sort)),
                AnyEvent::TrashAction(action) => Some(TrashTableEvent::Action(action)),
                AnyEvent::LiveAction(_)
                | AnyEvent::Toggle(_)
                | AnyEvent::Extend(_)
                | AnyEvent::EndRename { .. } => None,
            })
            .collect()
    }
}

impl TableCore<'_> {
    fn show(
        &self,
        ui: &mut Ui,
        rows: &[Row<'_>],
        mut rename: Option<&mut InlineRename>,
    ) -> Vec<AnyEvent> {
        let tokens = theme::tokens(ui.ctx());
        let mut events = Vec::new();
        let now_utc = Utc::now();
        let now = now_utc.with_timezone(&Local).naive_local();
        let local = |at: Option<DateTime<Utc>>| at.map(|at| at.with_timezone(&Local).naive_local());
        let days: Vec<_> = rows.iter().map(|row| row.day).collect();
        let separate = self.sort.separates_days();
        let lines = lines(&days, separate);

        // The selected row's menu from the keyboard, scrolled into view.
        let keyboard_menu = self
            .selected
            .filter(|_| self.keys && !ui.ctx().text_edit_focused() && !Popup::is_any_open(ui.ctx()))
            .and_then(|selected| {
                lines.iter().position(
                    |line| matches!(*line, Line::Row(row) if rows[row].snapshot.id == selected),
                )
            })
            .filter(|_| menu_key_pressed(ui));
        let position = |id: &str| {
            lines
                .iter()
                .position(|line| matches!(*line, Line::Row(row) if rows[row].snapshot.id == id))
        };
        let keyboard_move = self.selected.filter(|_| self.move_menu).and_then(position);
        let renaming = rename.as_ref().and_then(|rename| position(&rename.id));
        let follow = self.follow.and_then(position);

        let width = ui.available_width();
        let left = ui.max_rect().left();
        let layout = Layout::new(self.columns, Rangef::new(left, left + width));
        self.header(ui, &layout, &tokens, &mut events);

        if rows.is_empty() {
            return events;
        }

        egui::ScrollArea::vertical()
            .id_salt(self.scroll_id)
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(ROW_HEIGHT * lines.len() as f32);
                let top = ui.max_rect().top();
                let x = ui.max_rect().x_range();
                // The scroll bar can take some of the width the header had.
                let layout = Layout::new(self.columns, x);
                let reveal = self.reveal.and_then(|reveal| {
                    lines.iter().position(
                        |line| matches!(*line, Line::Row(row) if rows[row].snapshot.id == reveal),
                    )
                });
                if let Some(index) = reveal.or(keyboard_menu).or(keyboard_move) {
                    let y = top + index as f32 * ROW_HEIGHT;
                    ui.scroll_to_rect(
                        Rect::from_x_y_ranges(x, y..=y + ROW_HEIGHT),
                        Some(egui::Align::Center),
                    );
                } else if let Some(index) = follow {
                    let y = top + index as f32 * ROW_HEIGHT;
                    ui.scroll_to_rect(Rect::from_x_y_ranges(x, y..=y + ROW_HEIGHT), None);
                }
                let first = (viewport.min.y / ROW_HEIGHT).floor().max(0.0) as usize;
                let last = ((viewport.max.y / ROW_HEIGHT).ceil() as usize + 1).min(lines.len());
                // A row whose menu the keyboard opens, or whose label is being
                // edited, is drawn even while it scrolls into view, so the
                // menu stays open and the editor keeps its focus.
                let mut offscreen: Vec<usize> = [keyboard_menu, keyboard_move, renaming]
                    .into_iter()
                    .flatten()
                    .filter(|index| !(first..last).contains(index))
                    .collect();
                offscreen.sort_unstable();
                offscreen.dedup();
                for index in (first..last).chain(offscreen) {
                    let line = &lines[index];
                    let y = top + index as f32 * ROW_HEIGHT;
                    let rect = Rect::from_x_y_ranges(x, y..=y + ROW_HEIGHT);
                    match *line {
                        Line::Day(day) => day_separator(ui, rect, &layout, day, now, &tokens),
                        Line::Row(row) => self.row(
                            ui,
                            rect,
                            &layout,
                            &rows[row],
                            local(rows[row].time),
                            local(rows[row].deleted_at),
                            now,
                            now_utc,
                            separate,
                            RowKeys {
                                open_menu: keyboard_menu == Some(index),
                                open_move: keyboard_move == Some(index),
                                rename: rename.as_deref_mut().filter(|_| renaming == Some(index)),
                            },
                            &tokens,
                            &mut events,
                        ),
                    }
                }
            });
        events
    }

    fn header(&self, ui: &mut Ui, layout: &Layout, tokens: &Tokens, events: &mut Vec<AnyEvent>) {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), HEADER_HEIGHT), Sense::hover());
        let font = egui::TextStyle::Small.resolve(ui.style());
        for &(column, x) in &layout.cells {
            let cell = Rect::from_x_y_ranges(x, rect.y_range());
            let active = self.sort.column == column;
            let response =
                ui.interact(cell, ui.scope_id().with(("header", column)), Sense::click());
            let direction = if self.sort.descending {
                "descending"
            } else {
                "ascending"
            };
            let access_label = if active {
                format!("{}, sorted {direction}", column.title())
            } else {
                format!("Sort by {}", column.title())
            };
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &access_label));
            let color = if response.hovered() {
                tokens.ink
            } else if active {
                tokens.body
            } else {
                tokens.dim
            };
            let painter = ui.painter();
            let galley = painter.layout_no_wrap(column.title().to_owned(), font.clone(), color);
            let text_width = galley.size().x;
            let text_left = if column.right_aligned() {
                cell.right() - text_width
            } else {
                cell.left()
            };
            painter.galley(
                pos2(text_left, cell.center().y - galley.size().y / 2.0),
                galley,
                color,
            );
            if active {
                let arrow = if self.sort.descending {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                };
                let side = 10.0;
                let arrow_left = if column.right_aligned() {
                    text_left - side - 2.0
                } else {
                    text_left + text_width + 2.0
                };
                let arrow_rect = Rect::from_center_size(
                    pos2(arrow_left + side / 2.0, cell.center().y),
                    vec2(side, side),
                );
                icons::paint(painter, arrow_rect, arrow, color);
            }
            let clicked = response.clicked();
            let tooltip = if active {
                format!("Reverse sort by {}", column.title())
            } else {
                format!("Sort by {}", column.title())
            };
            let _ = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tooltip);
            if clicked {
                events.push(AnyEvent::Sort(self.sort.toggle(column)));
            }
        }
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, tokens.line),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        ui: &mut Ui,
        rect: Rect,
        layout: &Layout,
        row: &Row,
        at: Option<NaiveDateTime>,
        deleted: Option<NaiveDateTime>,
        now: NaiveDateTime,
        now_utc: DateTime<Utc>,
        under_separator: bool,
        keys: RowKeys,
        tokens: &Tokens,
        events: &mut Vec<AnyEvent>,
    ) {
        let RowKeys {
            open_menu,
            open_move,
            rename,
        } = keys;
        let snapshot = row.snapshot;
        let id = ui.scope_id().with(("snapshot_row", &snapshot.id));
        let live_menu = match self.mode {
            TableMode::Live { menu, .. } => Some(menu),
            TableMode::Trash { .. } => None,
        };
        let multi = live_menu.map_or(&[][..], |menu| menu.selection);
        let primary = self.selected == Some(snapshot.id.as_str());
        let selected = primary || multi.iter().any(|selected| selected.id == snapshot.id);

        let label = snapshot
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned);
        let kind = kind_name(snapshot);
        let folder = snapshot.folder.clone();
        let location = clean_location(snapshot).map(str::to_owned);
        let when = at.map_or_else(
            || absolute_when(snapshot),
            |at| when_label(at, now, under_separator),
        );
        let deleted_text =
            deleted.map_or_else(|| "—".to_owned(), |at| when_label(at, now, under_separator));
        let never_expires = matches!(
            self.mode,
            TableMode::Trash {
                never_expires: true,
                ..
            }
        );
        let primary_time = match self.mode {
            TableMode::Live { .. } => &when,
            TableMode::Trash { .. } => &deleted_text,
        };
        let description = row_description(row, primary_time);

        // The row first, then the gutter on top: a gutter click is not also
        // a row click.
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &description));
        if selected {
            ui.painter()
                .rect_filled(rect, 0.0, tokens.surfaces.selection);
            // Among several, the one the details and single actions use.
            if primary && multi.len() > 1 {
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    (1.0, tokens.accent.gamma_multiply(0.6)),
                    egui::StrokeKind::Inside,
                );
            }
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, tokens.surfaces.panel);
        }
        if row.marker == Marker::QuickSlot {
            let bar = Rect::from_min_size(rect.min, vec2(ACCENT_BAR, rect.height()));
            ui.painter().rect_filled(bar, 0.0, tokens.accent);
        }

        let menu = id.with("menu");
        let menu_open = Popup::is_id_open(ui.ctx(), menu);
        let more_rect = Rect::from_center_size(
            pos2(rect.right() - MORE_BUTTON / 2.0 - 2.0, rect.center().y),
            vec2(MORE_BUTTON, ROW_HEIGHT - 6.0),
        );
        let show_more = menu_open || ui.rect_contains_pointer(rect);

        let mut tooltip = None;
        let mut label_cell = None;
        let pointer = response
            .hover_pos()
            .filter(|pointer| !(show_more && more_rect.contains(*pointer)));
        let created_under_separator = under_separator && self.sort.column == Column::When;
        for &(column, x) in &layout.cells {
            let cell = Rect::from_x_y_ranges(x, rect.y_range());
            if column == Column::Label {
                label_cell = Some(cell);
                if rename.is_some() {
                    continue;
                }
            }
            let (text, full, color) = match column {
                Column::Label => match &label {
                    Some(label) => (label.clone(), Some(label.clone()), tokens.ink),
                    None => (
                        unlabelled_title(snapshot, at, now, created_under_separator),
                        None,
                        tokens.dim,
                    ),
                },
                Column::Kind => (kind.to_owned(), None, tokens.body),
                Column::Folder => match &folder {
                    Some(folder) => (folder.clone(), Some(folder.clone()), tokens.body),
                    None => (String::new(), None, tokens.dim),
                },
                Column::Location => match &location {
                    Some(location) => (location.clone(), Some(location.clone()), tokens.body),
                    None => (String::new(), None, tokens.dim),
                },
                // Absolute on hover, always.
                Column::When => (when.clone(), Some(absolute_when(snapshot)), tokens.body),
                Column::Attempts => (attempts_label(snapshot.attempts), None, tokens.dim),
                Column::Size => (size_label(snapshot.archive_size), None, tokens.dim),
                Column::Deleted => (
                    deleted_text.clone(),
                    deleted.map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string()),
                    if deleted.is_some() {
                        tokens.body
                    } else {
                        tokens.dim
                    },
                ),
                Column::Expires => {
                    let text = expires_label(row.expires_at, now_utc, never_expires);
                    let full = if never_expires {
                        Some("Snapshots stay in the Trash until you delete them for good.".into())
                    } else {
                        row.expires_at.map(|at| {
                            format!(
                                "Deleted for good after {}",
                                at.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                            )
                        })
                    };
                    let color = if row.expires_at.is_some() && !never_expires {
                        tokens.body
                    } else {
                        tokens.dim
                    };
                    (text, full, color)
                }
            };
            let elided = cell_text(ui, cell, &text, color, column.right_aligned());
            let explains =
                matches!(column, Column::When | Column::Deleted | Column::Expires) || elided;
            if explains && pointer.is_some_and(|pointer| cell.contains(pointer)) {
                tooltip = full;
            }
        }
        let target = live_menu.map(|context| MenuTarget {
            snapshot,
            quick_slot: row.marker == Marker::QuickSlot,
            context,
        });
        let modifiers = ui.input(|input| input.modifiers);
        if response.clicked() {
            events.push(if target.is_none() {
                AnyEvent::Select(snapshot.id.clone())
            } else if modifiers.command {
                AnyEvent::Toggle(snapshot.id.clone())
            } else if modifiers.shift {
                AnyEvent::Extend(snapshot.id.clone())
            } else {
                AnyEvent::Select(snapshot.id.clone())
            });
        } else if response.secondary_clicked() && !selected {
            // Right-click selects the row, then opens its menu; inside a
            // multi-selection the menu acts on all of it.
            events.push(AnyEvent::Select(snapshot.id.clone()));
        }
        // Double-clicking the label renames it.
        if let Some(target) = &target
            && response.double_clicked()
            && !modifiers.any()
            && rename.is_none()
            && label_cell
                .zip(response.interact_pointer_pos())
                .is_some_and(|(cell, pointer)| cell.contains(pointer))
            && snapshot_menu::state(target, snapshot_menu::Item::Rename)
                == snapshot_menu::State::Enabled
        {
            events.push(AnyEvent::LiveAction(SnapshotAction::StartRename {
                id: snapshot.id.clone(),
            }));
        }
        if let (Some(rename), Some(cell)) = (rename, label_cell) {
            label_editor(ui, cell, id, rename, events);
        }

        let gutter = Rect::from_x_y_ranges(layout.gutter, rect.y_range());
        if let Some(action) = marker_gutter(ui, gutter, id, row, self.marker_icon, tokens) {
            events.push(AnyEvent::LiveAction(action));
        }

        let more_clicked =
            show_more && more_button(ui, more_rect, id, selected, menu_open, tokens).clicked();
        if open_menu || open_move {
            // Arrow keys move from the row into its menu.
            response.request_focus();
        }
        if let Some(event) = self.row_menu(&response, menu, open_menu, more_clicked, row) {
            events.push(event);
        }
        // Move to on its own, opened at the row by the M key.
        if let Some(target) = &target
            && let Some(action) = Popup::menu(&response)
                .id(id.with("move_menu"))
                .open_memory(open_move.then_some(SetOpenCommand::Bool(true)))
                .align(RectAlign::BOTTOM_START)
                .accessible_name("Move to")
                .show(|ui| move_menu(ui, target))
                .and_then(|shown| shown.inner)
        {
            events.push(AnyEvent::LiveAction(action));
        }
        if let Some(tooltip) = tooltip {
            response.on_hover_text_at_pointer(tooltip);
        }
    }

    /// The row's menu: at the pointer when right-clicked, otherwise under the
    /// row, lined up with its `⋯`.
    fn row_menu(
        &self,
        row_response: &egui::Response,
        menu: Id,
        open_menu: bool,
        more_clicked: bool,
        row: &Row,
    ) -> Option<AnyEvent> {
        let open = if row_response.secondary_clicked() || open_menu {
            Some(SetOpenCommand::Bool(true))
        } else if more_clicked {
            Some(SetOpenCommand::Toggle)
        } else {
            None
        };
        let at_pointer = row_response.secondary_clicked()
            || (open.is_none() && Popup::position_of_id(&row_response.ctx, menu).is_some());
        let popup = Popup::menu(row_response).id(menu).open_memory(open);
        let popup = if at_pointer {
            popup.anchor(PopupAnchor::PointerFixed)
        } else {
            popup.align(RectAlign::BOTTOM_END)
        };
        match self.mode {
            TableMode::Live { menu: context, .. } => {
                let target = MenuTarget {
                    snapshot: row.snapshot,
                    quick_slot: row.marker == Marker::QuickSlot,
                    context,
                };
                popup
                    .accessible_name("Snapshot actions")
                    .show(|ui| snapshot_menu(ui, &target))
                    .and_then(|shown| shown.inner)
                    .map(AnyEvent::LiveAction)
            }
            TableMode::Trash { writing, .. } => popup
                .accessible_name("Trash actions")
                .show(|ui| trash_menu(ui, row.snapshot, writing))
                .and_then(|shown| shown.inner)
                .map(AnyEvent::TrashAction),
        }
    }
}

/// What the keyboard asked of one row.
struct RowKeys<'r> {
    /// Open its menu (Shift+F10 / the Menu key).
    open_menu: bool,
    /// Open Move to at it (M).
    open_move: bool,
    /// Its label is being edited.
    rename: Option<&'r mut InlineRename>,
}

/// The label being edited in its cell. It starts with the text selected;
/// once it loses focus (Enter, Tab, a click elsewhere, or Esc) the table
/// reports [`TableEvent::EndRename`].
fn label_editor(
    ui: &mut Ui,
    cell: Rect,
    row_id: Id,
    rename: &mut InlineRename,
    events: &mut Vec<AnyEvent>,
) {
    let rect = Rect::from_x_y_ranges(
        cell.left() - 4.0..=cell.right(),
        cell.top() + 2.0..=cell.bottom() - 2.0,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let mut edit = egui::TextEdit::singleline(&mut rename.draft)
        .id(row_id.with("rename"))
        .desired_width(rect.width())
        .margin(vec2(4.0, 1.0))
        .show(&mut child);
    let response = edit.response.response.clone();
    rename.drawn = ui.ctx().cumulative_pass_nr();
    if !rename.started {
        rename.started = true;
        response.request_focus();
        edit.state
            .cursor
            .set_char_range(Some(CCursorRange::select_all_str(&rename.draft)));
        edit.state.store(ui.ctx(), response.id);
    } else if !response.has_focus() {
        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        events.push(AnyEvent::EndRename { cancelled });
    }
}

/// The row menu in the Trash view: Restore from Trash and Delete for good….
fn trash_menu(ui: &mut Ui, snapshot: &SnapshotSummary, writing: bool) -> Option<TrashAction> {
    let tokens = theme::tokens(ui.ctx());
    let mut chosen = None;
    let restore = ui.add_enabled(!writing, egui::Button::new("Restore from Trash"));
    if restore.clicked() {
        chosen = Some(TrashAction::Restore {
            id: snapshot.id.clone(),
        });
    }
    if writing {
        restore.on_disabled_hover_text(super::snapshot_menu::WAIT);
    }
    let delete_label = if writing {
        egui::RichText::new("Delete for good…")
    } else {
        egui::RichText::new("Delete for good…").color(tokens.bad)
    };
    let delete = ui.add_enabled(!writing, egui::Button::new(delete_label));
    if delete.clicked() {
        chosen = Some(TrashAction::DeleteForever {
            id: snapshot.id.clone(),
        });
    }
    if writing {
        delete.on_disabled_hover_text(super::snapshot_menu::WAIT);
    } else {
        delete.on_hover_text("Permanently remove this snapshot from disk");
    }
    chosen
}

/// Paints `text` in one line, ellipsised to fit `cell`. True when it was cut.
fn cell_text(ui: &Ui, cell: Rect, text: &str, color: Color32, right: bool) -> bool {
    if text.is_empty() || cell.width() <= 0.0 {
        return false;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping {
        max_width: cell.width(),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let anchor = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let pos = anchor
        .anchor_size(
            if right {
                cell.right_center()
            } else {
                cell.left_center()
            },
            galley.size(),
        )
        .min;
    ui.painter().galley(pos, galley, color);
    elided
}

/// The `⋯` that opens a row's menu, shown while the row is hovered or its
/// menu is open.
fn more_button(
    ui: &Ui,
    rect: Rect,
    row_id: Id,
    selected: bool,
    menu_open: bool,
    tokens: &Tokens,
) -> egui::Response {
    let response = ui.interact(rect, row_id.with("more"), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Snapshot actions"));
    // Covers the cell text underneath.
    let fill = if selected {
        tokens.surfaces.selection
    } else {
        tokens.surfaces.panel
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    if response.hovered() || menu_open {
        ui.painter()
            .rect_stroke(rect, 4.0, (1.0, tokens.line), egui::StrokeKind::Inside);
    }
    let color = if response.hovered() || menu_open {
        tokens.ink
    } else {
        tokens.dim
    };
    let glyph = Rect::from_center_size(rect.center(), egui::Vec2::splat(MARKER));
    icons::paint(ui.painter(), glyph, Icon::More, color);
    response.on_hover_text("Snapshot actions")
}

/// The marker or warning glyph in a row's gutter. Clicking an available
/// gutter asks for the snapshot to become the quick slot.
fn marker_gutter(
    ui: &Ui,
    gutter: Rect,
    row_id: Id,
    row: &Row,
    icon: Icon,
    tokens: &Tokens,
) -> Option<SnapshotAction> {
    if row.marker == Marker::None {
        return None;
    }
    let glyph = Rect::from_center_size(gutter.center(), egui::Vec2::splat(MARKER));
    let clickable = row.marker == Marker::Available;
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(gutter, row_id.with("marker"), sense);
    let (label, tooltip) = match row.marker {
        Marker::QuickSlot => ("Quick slot", QUICK_SLOT_TOOLTIP.to_owned()),
        Marker::Pending => (
            "Making this the quick slot",
            "Making this the quick slot…".to_owned(),
        ),
        Marker::Available => (
            "Make quick slot",
            "Make quick slot: Quickload will restore this".to_owned(),
        ),
        Marker::Waiting => (
            "Make quick slot",
            "Wait for the quick slot change to finish".to_owned(),
        ),
        Marker::Incomplete => ("Incomplete snapshot", incomplete_reason(row.snapshot)),
        Marker::GhostQuickSlot => (
            "Former quick slot",
            "Was the quick slot when deleted".to_owned(),
        ),
        Marker::None => unreachable!(),
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, clickable, label));
    match row.marker {
        Marker::QuickSlot => icons::paint(ui.painter(), glyph, icon, tokens.accent),
        Marker::Pending => Spinner::new()
            .size(MARKER - 2.0)
            .color(tokens.accent)
            .paint_at(ui, glyph),
        Marker::Incomplete => icons::paint_toned(ui, glyph, Icon::Warning, Tone::Warn),
        Marker::GhostQuickSlot => {
            let ghost = tokens.dim.gamma_multiply(0.75);
            icons::paint(ui.painter(), glyph, icon, ghost);
        }
        Marker::Available | Marker::Waiting => {
            if response.hovered() {
                let faint = tokens.dim.gamma_multiply(0.6);
                icons::paint(ui.painter(), glyph, icon, faint);
            }
        }
        Marker::None => {}
    }
    let clicked = response.clicked();
    let _ = response.on_hover_text(tooltip);
    clicked.then(|| SnapshotAction::MakeQuickSlot {
        id: row.snapshot.id.clone(),
    })
}

fn day_separator(
    ui: &Ui,
    rect: Rect,
    layout: &Layout,
    day: Option<NaiveDate>,
    now: NaiveDateTime,
    tokens: &Tokens,
) {
    let painter = ui.painter();
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text = day_label(day, now.date());
    let galley = painter.layout_no_wrap(text, font, tokens.dim);
    let left = layout.gutter.max;
    let y = rect.center().y + 2.0;
    let text_rect = Align2::LEFT_CENTER.anchor_size(pos2(left, y), galley.size());
    let line_from = text_rect.right() + GAP;
    painter.galley(text_rect.min, galley, tokens.dim);
    if line_from < rect.right() {
        painter.hline(
            Rangef::new(line_from, rect.right()),
            y.round() + 0.5,
            egui::Stroke::new(1.0, tokens.line),
        );
    }
}

/// What a screen reader says for a row.
fn row_description(row: &Row, when: &str) -> String {
    let snapshot = row.snapshot;
    let mut parts = vec![
        snapshot
            .label
            .clone()
            .unwrap_or_else(|| "Unlabelled".to_owned()),
        kind_name(snapshot).to_owned(),
    ];
    if let Some(folder) = &snapshot.folder {
        parts.push(folder.clone());
    }
    if let Some(location) = clean_location(snapshot) {
        parts.push(format!("at {location}"));
    }
    parts.push(when.to_owned());
    if snapshot.attempts > 0 {
        let unit = if snapshot.attempts == 1 {
            "attempt"
        } else {
            "attempts"
        };
        parts.push(format!("{} {unit}", snapshot.attempts));
    }
    match row.marker {
        Marker::QuickSlot => parts.push("quick slot".to_owned()),
        Marker::GhostQuickSlot => parts.push("former quick slot".to_owned()),
        Marker::Incomplete => parts.push("incomplete".to_owned()),
        _ => {}
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{snapshot::SnapshotKind, types::SnapshotIntegrity};

    fn snapshot(id: &str, created_at: Option<&str>, kind: Option<SnapshotKind>) -> SnapshotSummary {
        SnapshotSummary {
            id: format!("ds3/{id}"),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: created_at.map(str::to_owned),
            kind,
            label: None,
            folder: None,
            location: None,
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    fn quick(id: &str) -> SnapshotSummary {
        snapshot(id, None, Some(SnapshotKind::Quick))
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        date(y, m, d).and_hms_opt(h, min, 0).unwrap()
    }

    #[test]
    fn a_separator_starts_each_new_day_only_when_sorted_by_time() {
        let tue = Some(date(2026, 12, 8));
        let mon = Some(date(2026, 12, 7));
        assert_eq!(
            lines(&[tue, tue, mon, None], true),
            [
                Line::Day(tue),
                Line::Row(0),
                Line::Row(1),
                Line::Day(mon),
                Line::Row(2),
                Line::Day(None),
                Line::Row(3),
            ]
        );
        assert_eq!(lines(&[tue, tue], false), [Line::Row(0), Line::Row(1)]);
        assert!(lines(&[], true).is_empty());
        assert!(Sort::default().separates_days());
        assert!(!Sort::default_for(Column::Label).separates_days());
    }

    #[test]
    fn days_are_named_relative_to_today() {
        let today = date(2026, 12, 12);
        assert_eq!(day_label(Some(today), today), "Today");
        assert_eq!(day_label(Some(date(2026, 12, 11)), today), "Yesterday");
        assert_eq!(day_label(Some(date(2026, 12, 8)), today), "Tue 8 Dec");
        assert_eq!(day_label(Some(date(2025, 12, 8)), today), "Mon 8 Dec 2025");
        assert_eq!(day_label(None, today), "Unknown date");
        // Yesterday across a year boundary.
        assert_eq!(
            day_label(Some(date(2025, 12, 31)), date(2026, 1, 1)),
            "Yesterday"
        );
    }

    #[test]
    fn times_today_are_relative_and_earlier_times_absolute() {
        let now = at(2026, 12, 12, 14, 32);
        assert_eq!(when_label(now, now, true), "just now");
        assert_eq!(when_label(at(2026, 12, 12, 14, 27), now, true), "5 min ago");
        assert_eq!(
            when_label(at(2026, 12, 12, 13, 33), now, true),
            "59 min ago"
        );
        assert_eq!(when_label(at(2026, 12, 12, 11, 0), now, true), "3 h ago");
        // A clock that's a little behind the snapshot's.
        assert_eq!(when_label(at(2026, 12, 12, 14, 40), now, true), "just now");

        let now = at(2026, 12, 12, 0, 5);
        let yesterday = at(2026, 12, 11, 23, 50);
        // The separator already names the day.
        assert_eq!(when_label(yesterday, now, true), "23:50");
        assert_eq!(when_label(yesterday, now, false), "11 Dec 23:50");
        assert_eq!(when_label(at(2025, 3, 2, 9, 0), now, false), "2 Mar 2025");
    }

    #[test]
    fn unlabelled_rows_are_titled_by_kind_and_time() {
        let now = at(2026, 12, 12, 14, 32);
        let quick = snapshot("20261212T092100.000Z", None, Some(SnapshotKind::Quick));
        assert_eq!(
            unlabelled_title(&quick, Some(at(2026, 12, 12, 9, 21)), now, false),
            "Quicksave · 09:21"
        );
        let manual = snapshot("20261210T133500.000Z", None, Some(SnapshotKind::Manual));
        assert_eq!(
            unlabelled_title(&manual, Some(at(2026, 12, 10, 13, 35)), now, true),
            "Manual snapshot · 13:35"
        );
        assert_eq!(
            unlabelled_title(&manual, Some(at(2026, 12, 10, 13, 35)), now, false),
            "Manual snapshot · 10 Dec 13:35"
        );
        let broken = snapshot("20261210T133500.000Z", None, None);
        assert_eq!(
            unlabelled_title(&broken, None, now, true),
            "Incomplete snapshot"
        );
    }

    #[test]
    fn sizes_are_short_and_attempts_blank_at_zero() {
        assert_eq!(size_label(None), "—");
        assert_eq!(size_label(Some(512)), "512 B");
        assert_eq!(size_label(Some(1536)), "1.5 KB");
        assert_eq!(size_label(Some(48 * 1024)), "48 KB");
        assert_eq!(size_label(Some(12 * 1024 * 1024 / 10)), "1.2 MB");
        assert_eq!(attempts_label(0), "");
        assert_eq!(attempts_label(18), "18");
    }

    #[test]
    fn each_column_sorts_both_ways_with_missing_values_last_and_ties_newest_first() {
        fn quick_with(id: &str, set: impl FnOnce(&mut SnapshotSummary)) -> SnapshotSummary {
            let mut snapshot = quick(id);
            set(&mut snapshot);
            snapshot
        }
        let labelled = |id, label: &str| quick_with(id, |s| s.label = Some(label.into()));
        let filed = |id, folder: &str| quick_with(id, |s| s.folder = Some(folder.into()));
        let located = |id, at: &str| quick_with(id, |s| s.location = Some(at.into()));
        let sized = |id, size| quick_with(id, |s| s.archive_size = Some(size));
        let tried = |id, attempts| quick_with(id, |s| s.attempts = attempts);
        let folder = |name: &str| FolderInfo {
            name: name.into(),
            snapshot_count: 1,
        };

        /// One column: its rows on the first click, and on the second.
        struct Case {
            column: Column,
            descending_first: bool,
            snapshots: Vec<SnapshotSummary>,
            folders: Vec<FolderInfo>,
            first: Vec<&'static str>,
            second: Vec<&'static str>,
        }
        let cases = [
            Case {
                column: Column::When,
                descending_first: true,
                snapshots: vec![
                    // Older by its metadata than its ID says.
                    snapshot(
                        "20261212T100000.000Z",
                        Some("2026-12-01T10:00:00Z"),
                        Some(SnapshotKind::Manual),
                    ),
                    quick("20261210T100000.000Z"),
                    quick("20261210T100000.000Z-01"),
                    snapshot("not-a-timestamp", None, None),
                ],
                folders: Vec::new(),
                first: vec![
                    "20261210T100000.000Z-01",
                    "20261210T100000.000Z",
                    "20261212T100000.000Z",
                    "not-a-timestamp",
                ],
                second: vec![
                    "20261212T100000.000Z",
                    "20261210T100000.000Z-01",
                    "20261210T100000.000Z",
                    "not-a-timestamp",
                ],
            },
            Case {
                column: Column::Label,
                descending_first: false,
                snapshots: vec![
                    labelled("20261210T100000.000Z", "Attempt 10"),
                    labelled("20261210T090000.000Z", "attempt 2"),
                    labelled("20261210T110000.000Z", "Attempt 2"),
                    quick("20261212T120000.000Z"),
                    labelled("20261211T120000.000Z", "   "),
                ],
                folders: Vec::new(),
                first: vec![
                    // Natural order, ignoring case; ties newest first.
                    "20261210T110000.000Z",
                    "20261210T090000.000Z",
                    "20261210T100000.000Z",
                    // Unlabelled (and blank) last, newest first.
                    "20261212T120000.000Z",
                    "20261211T120000.000Z",
                ],
                second: vec![
                    "20261210T100000.000Z",
                    "20261210T110000.000Z",
                    "20261210T090000.000Z",
                    "20261212T120000.000Z",
                    "20261211T120000.000Z",
                ],
            },
            Case {
                column: Column::Kind,
                descending_first: false,
                snapshots: vec![
                    snapshot("20261210T100000.000Z", None, None),
                    snapshot("20261210T100001.000Z", None, Some(SnapshotKind::Safety)),
                    snapshot("20261210T100002.000Z", None, Some(SnapshotKind::Auto)),
                    snapshot("20261210T100003.000Z", None, Some(SnapshotKind::Quick)),
                    snapshot("20261210T100004.000Z", None, Some(SnapshotKind::Manual)),
                    snapshot("20261210T100004.000Z-01", None, Some(SnapshotKind::Manual)),
                ],
                folders: Vec::new(),
                // Manual, quick, auto, safety, incomplete.
                first: vec![
                    "20261210T100004.000Z-01",
                    "20261210T100004.000Z",
                    "20261210T100003.000Z",
                    "20261210T100002.000Z",
                    "20261210T100001.000Z",
                    "20261210T100000.000Z",
                ],
                second: vec![
                    "20261210T100000.000Z",
                    "20261210T100001.000Z",
                    "20261210T100002.000Z",
                    "20261210T100003.000Z",
                    "20261210T100004.000Z-01",
                    "20261210T100004.000Z",
                ],
            },
            Case {
                column: Column::Folder,
                descending_first: false,
                snapshots: vec![
                    filed("20261210T100000.000Z", "any%"),
                    filed("20261210T090000.000Z", "Bosses"),
                    filed("20261210T110000.000Z", "Other"),
                    filed("20261210T080000.000Z", "Archive"),
                    quick("20261212T120000.000Z"),
                ],
                folders: vec![folder("Bosses"), folder("Any%")],
                first: vec![
                    "20261210T090000.000Z", // Bosses, the user's first folder
                    "20261210T100000.000Z", // Any%, matched ignoring case
                    "20261210T080000.000Z", // Archive and Other aren't in the
                    "20261210T110000.000Z", // user's order: by name after it
                    "20261212T120000.000Z", // Unfiled last
                ],
                second: vec![
                    "20261210T110000.000Z",
                    "20261210T080000.000Z",
                    "20261210T100000.000Z",
                    "20261210T090000.000Z",
                    "20261212T120000.000Z",
                ],
            },
            Case {
                column: Column::Location,
                descending_first: false,
                snapshots: vec![
                    located("20261210T100000.000Z", "stormhill"),
                    located("20261210T090000.000Z", "Altus Plateau"),
                    located("20261210T110000.000Z", "  Liurnia "),
                    located("20261210T120000.000Z", "   "),
                    quick("20261212T120000.000Z"),
                ],
                folders: Vec::new(),
                first: vec![
                    "20261210T090000.000Z", // Altus Plateau
                    "20261210T110000.000Z", // Liurnia
                    "20261210T100000.000Z", // stormhill
                    "20261212T120000.000Z", // None, newest first
                    "20261210T120000.000Z", // Blank counts as none
                ],
                second: vec![
                    "20261210T100000.000Z",
                    "20261210T110000.000Z",
                    "20261210T090000.000Z",
                    "20261212T120000.000Z",
                    "20261210T120000.000Z",
                ],
            },
            Case {
                column: Column::Size,
                descending_first: true,
                snapshots: vec![
                    sized("20261210T100000.000Z", 100),
                    sized("20261210T090000.000Z", 5000),
                    quick("20261212T120000.000Z"),
                ],
                folders: Vec::new(),
                first: vec![
                    "20261210T090000.000Z",
                    "20261210T100000.000Z",
                    "20261212T120000.000Z",
                ],
                second: vec![
                    "20261210T100000.000Z",
                    "20261210T090000.000Z",
                    "20261212T120000.000Z",
                ],
            },
            Case {
                column: Column::Attempts,
                descending_first: true,
                snapshots: vec![
                    tried("20261210T080000.000Z", 0),
                    tried("20261210T100000.000Z", 2),
                    tried("20261210T090000.000Z", 10),
                    tried("20261212T120000.000Z", 0),
                ],
                folders: Vec::new(),
                first: vec![
                    "20261210T090000.000Z", // 10
                    "20261210T100000.000Z", // 2
                    "20261212T120000.000Z", // 0, newer
                    "20261210T080000.000Z", // 0, older
                ],
                second: vec![
                    "20261212T120000.000Z",
                    "20261210T080000.000Z",
                    "20261210T100000.000Z",
                    "20261210T090000.000Z",
                ],
            },
        ];
        assert_eq!(Sort::default_for(Column::When), Sort::default());
        for case in &cases {
            // Clicking another column starts at that column's default direction,
            // and clicking it again reverses it.
            let first = Sort::trash_default().toggle(case.column);
            assert_eq!(first, Sort::default_for(case.column));
            assert_eq!(first.descending, case.descending_first, "{first:?}");
            let second = first.toggle(case.column);
            assert_eq!(second.descending, !first.descending);
            for (sort, expected) in [(first, &case.first), (second, &case.second)] {
                let ids: Vec<_> = rows(
                    &case.snapshots,
                    QuickSlotState::default(),
                    sort,
                    &case.folders,
                )
                .iter()
                .map(|row| row.snapshot.id.trim_start_matches("ds3/"))
                .collect();
                assert_eq!(ids, *expected, "{sort:?}");
            }
        }
    }

    #[test]
    fn natural_order_handles_numbers_case_and_punctuation() {
        assert_eq!(
            compare_natural_ci("Attempt 2", "Attempt 10"),
            Ordering::Less
        );
        assert_eq!(
            compare_natural_ci("attempt 2", "ATTEMPT 2"),
            Ordering::Equal
        );
        assert_eq!(
            compare_natural_ci("Act 1 - Boss 2", "Act 1 - Boss 10"),
            Ordering::Less
        );
        assert_eq!(
            compare_natural_ci("Attempt 02", "Attempt 2"),
            Ordering::Equal
        );
        assert_eq!(
            compare_natural_ci("100000000000000000000000000", "99999999999999999999999999"),
            Ordering::Greater
        );
        assert_eq!(compare_natural_ci("a ", "a1"), Ordering::Less);
        assert_eq!(compare_natural_ci("Boss", "Boss 2"), Ordering::Less);
    }

    #[test]
    fn sorts_save_by_name_and_unknown_or_trash_values_fall_back_to_when_desc() {
        // These names are in users' config files: they must not change.
        for (column, name) in [
            (Column::Label, "label"),
            (Column::Kind, "kind"),
            (Column::Folder, "folder"),
            (Column::Location, "location"),
            (Column::When, "when"),
            (Column::Attempts, "attempts"),
            (Column::Size, "size"),
        ] {
            for (descending, direction) in [(false, "asc"), (true, "desc")] {
                let sort = Sort { column, descending };
                let saved = format!("{name}.{direction}");
                assert_eq!(sort.as_config(), saved);
                assert_eq!(Sort::from_config(&saved), sort);
            }
        }
        for unknown in [
            "",
            "when",
            "label.up",
            "nope",
            "deleted.desc",
            "expires.asc",
        ] {
            assert_eq!(Sort::from_config(unknown), Sort::default(), "{unknown}");
        }
        // Trash sorts are never saved.
        assert_eq!(Sort::trash_default().as_config(), "when.desc");
        assert_eq!(Sort::default_for(Column::Expires).as_config(), "when.desc");
    }

    #[test]
    fn text_filter_matches_label_folder_kind_and_date() {
        let now = at(2026, 12, 12, 14, 32);
        let mut s = snapshot(
            "20261211T142100.000Z",
            Some("2026-12-11T14:21:00Z"),
            Some(SnapshotKind::Quick),
        );
        s.label = Some("Margit, fog gate".into());
        s.folder = Some("Bosses".into());
        s.location = Some("Stormhill".into());
        let local_at = Some(at(2026, 12, 11, 14, 21));

        for query in [
            "",
            "   ",
            "MARGIT",
            "fog gate",
            "bosses",
            "STORMHILL",
            "storm",
            "quick",
            "Quicksave",
            "2026-12-11",
            "14:21",
            "yesterday",
            "11 dec",
            "December",
        ] {
            assert!(
                matches_text_filter(&s, local_at, now, query),
                "expected match for {query:?}"
            );
        }
        assert!(!matches_text_filter(&s, local_at, now, "malenia"));
        assert!(!matches_text_filter(&s, local_at, now, "manual"));

        let broken = snapshot("bad", None, None);
        assert!(matches_text_filter(&broken, None, now, "incomplete"));
        assert!(matches_text_filter(&broken, None, now, "unknown date"));
        assert!(!matches_text_filter(&broken, None, now, "today"));
    }

    /// The rows' IDs as the window worked them out every frame before
    /// [`RowCache`]: filter the snapshots, then sort them.
    fn fresh_ids(input: RowsInput) -> Vec<String> {
        let now = input.now.naive_local();
        let shown: Vec<SnapshotSummary> = input
            .snapshots
            .iter()
            .filter(|s| input.kinds.shows(s) && input.view.shows(s))
            .filter(|s| matches_text_filter(s, local_created(s), now, input.text))
            .cloned()
            .collect();
        rows(&shown, QuickSlotState::default(), input.sort, input.folders)
            .iter()
            .map(|row| row.snapshot.id.clone())
            .collect()
    }

    fn cache_fixture() -> Vec<SnapshotSummary> {
        let mut boss = snapshot(
            "20261210T100000.000Z",
            Some("2026-12-10T10:00:00Z"),
            Some(SnapshotKind::Quick),
        );
        boss.label = Some("Attempt 10".into());
        boss.folder = Some("Bosses".into());
        boss.location = Some("Stormhill".into());
        let mut route = snapshot(
            "20261211T100000.000Z",
            Some("2026-12-11T10:00:00Z"),
            Some(SnapshotKind::Manual),
        );
        route.label = Some("Attempt 2".into());
        route.folder = Some("Any%".into());
        let mut safety = snapshot(
            "20261212T100000.000Z",
            Some("2026-12-12T10:00:00Z"),
            Some(SnapshotKind::Safety),
        );
        safety.location = Some("Limgrave".into());
        // Its time comes from its ID.
        let auto = snapshot("20261212T110000.000Z", None, Some(SnapshotKind::Auto));
        let broken = snapshot("broken", None, None);
        vec![boss, route, safety, auto, broken]
    }

    fn folder_order(names: &[&str]) -> Vec<FolderInfo> {
        names
            .iter()
            .map(|name| FolderInfo {
                name: (*name).into(),
                snapshot_count: 1,
            })
            .collect()
    }

    fn ids_of(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|row| row.snapshot.id.clone()).collect()
    }

    #[test]
    fn cached_rows_are_rebuilt_after_every_change_they_come_from() {
        use chrono::TimeZone;
        let mut snapshots = SnapshotList::from(cache_fixture());
        let mut kinds = KindFilter::default();
        let mut view = FolderView::All;
        let mut text = String::new();
        let mut sort = Sort::default();
        let mut folders = folder_order(&["Any%", "Bosses"]);
        let mut now = Local.with_ymd_and_hms(2026, 12, 12, 15, 0, 0).unwrap();
        let mut cache = RowCache::default();
        macro_rules! input {
            () => {
                RowsInput {
                    snapshots: &snapshots,
                    kinds,
                    view: &view,
                    text: &text,
                    sort,
                    folders: &folders,
                    now,
                }
            };
        }
        let mut previous = Vec::new();
        // The rows are what a fresh build gives, the IDs agree with them,
        // and (where `changes`) they differ from the step before, so the
        // step tests something.
        let mut check = |cache: &mut RowCache, input: RowsInput, step: &str, changes: bool| {
            let got = ids_of(&cache.rows(input, QuickSlotState::default()));
            assert_eq!(got, fresh_ids(input), "{step}");
            assert_eq!(*cache.update(input).ids(), *got, "{step}: IDs");
            assert_eq!(cache.len(), got.len(), "{step}: count");
            if changes {
                assert_ne!(got, previous, "{step}: should change the rows");
            }
            previous = got;
        };

        check(&mut cache, input!(), "first build", true);
        kinds.safety = true;
        check(&mut cache, input!(), "kind filter", true);
        text = "attempt".into();
        check(&mut cache, input!(), "text filter", true);
        text = "yesterday".into();
        check(&mut cache, input!(), "text filter by day", true);
        now += chrono::Duration::days(1);
        check(&mut cache, input!(), "the next day", true);
        text.clear();
        sort = Sort::default_for(Column::Label);
        check(&mut cache, input!(), "sort column", true);
        sort = sort.toggle(Column::Label);
        check(&mut cache, input!(), "sort direction", true);
        sort = Sort::default_for(Column::Folder);
        check(&mut cache, input!(), "sort by folder", true);
        folders = folder_order(&["Bosses", "Any%"]);
        check(&mut cache, input!(), "folder order", true);
        view = FolderView::Folder("Bosses".into());
        check(&mut cache, input!(), "folder view", true);
        view = FolderView::Location("limgrave".into());
        check(&mut cache, input!(), "location view", true);

        // The snapshots change in place: a location set from the dialog
        // and a label from the table show at once.
        if let Some(snapshot) = snapshots.iter_mut().find(|s| s.location.is_none()) {
            snapshot.location = Some("Limgrave".into());
        }
        check(&mut cache, input!(), "location set", true);
        view = FolderView::All;
        sort = Sort::default_for(Column::Label);
        check(&mut cache, input!(), "label sort", true);
        if let Some(snapshot) = snapshots.iter_mut().find(|s| s.label.is_none()) {
            snapshot.label = Some("Attempt 1".into());
        }
        check(&mut cache, input!(), "rename", true);

        // A reload with a new snapshot, then another game.
        let mut reloaded = snapshots.to_vec();
        reloaded.push(quick("20261213T090000.000Z"));
        snapshots = reloaded.into();
        check(&mut cache, input!(), "new snapshot", true);
        snapshots.clear();
        check(&mut cache, input!(), "game switch", true);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn cached_rows_are_reused_while_nothing_changes_and_markers_stay_live() {
        let snapshots = SnapshotList::from(cache_fixture());
        let view = FolderView::All;
        let now = Local::now();
        let input = RowsInput {
            snapshots: &snapshots,
            kinds: KindFilter::default(),
            view: &view,
            text: "",
            sort: Sort::default(),
            folders: &[],
            now,
        };
        let mut cache = RowCache::default();
        let first = cache.update(input).ids();
        assert!(
            Rc::ptr_eq(&first, &cache.update(input).ids()),
            "the same input doesn't build the rows again"
        );

        // The quick slot isn't part of what's kept: the marker follows it.
        let boss = &snapshots[0].id;
        let route = &snapshots[1].id;
        let marker_of = |rows: &[Row], id: &str| {
            rows.iter()
                .find(|row| row.snapshot.id == id)
                .map(|row| row.marker)
        };
        let quick = |current| QuickSlotState {
            current: Some(current),
            pending: None,
        };
        let rows = cache.rows(input, quick(boss));
        assert_eq!(marker_of(&rows, boss), Some(Marker::QuickSlot));
        assert_eq!(marker_of(&rows, route), Some(Marker::Available));
        assert_eq!(marker_of(&rows, "ds3/broken"), Some(Marker::Incomplete));
        let rows = cache.rows(input, quick(route));
        assert_eq!(marker_of(&rows, boss), Some(Marker::Available));
        assert_eq!(marker_of(&rows, route), Some(Marker::QuickSlot));
        assert!(Rc::ptr_eq(&first, &cache.update(input).ids()));

        // Each row's day is its local creation day, as the separators
        // need it.
        for row in &rows {
            assert_eq!(
                row.day,
                local_created(row.snapshot).map(|at| at.date()),
                "{}",
                row.snapshot.id
            );
        }
    }

    #[test]
    fn the_counts_are_before_and_after_the_text_filter() {
        let snapshots = SnapshotList::from(cache_fixture());
        let view = FolderView::All;
        let mut cache = RowCache::default();
        let input = |text| RowsInput {
            snapshots: &snapshots,
            kinds: KindFilter::ALL,
            view: &view,
            text,
            sort: Sort::default(),
            folders: &[],
            now: Local::now(),
        };
        let rows = cache.update(input(""));
        assert_eq!((rows.len(), rows.in_view()), (5, 5));
        let rows = cache.update(input("attempt"));
        assert_eq!((rows.len(), rows.in_view()), (2, 5));
        let rows = cache.update(input("   "));
        assert_eq!((rows.len(), rows.in_view()), (5, 5), "a blank filter");
    }

    #[test]
    fn markers_follow_the_confirmed_quick_slot() {
        let a = quick("20261210T100000.000Z");
        let b = quick("20261211T100000.000Z");
        let mut broken = quick("20261212T100000.000Z");
        broken.warnings.push(SnapshotWarning::MissingArchive);
        let incomplete = snapshot("20261212T110000.000Z", None, None);

        let state = QuickSlotState {
            current: Some(&a.id),
            pending: None,
        };
        assert_eq!(state.marker(&a), Marker::QuickSlot);
        assert_eq!(state.marker(&b), Marker::Available);
        assert_eq!(state.marker(&broken), Marker::Incomplete);
        assert_eq!(state.marker(&incomplete), Marker::Incomplete);

        let state = QuickSlotState {
            current: Some(&a.id),
            pending: Some(&b.id),
        };
        // The marker stays put until the core confirms the change.
        assert_eq!(state.marker(&a), Marker::QuickSlot);
        assert_eq!(state.marker(&b), Marker::Pending);
        assert_eq!(state.marker(&incomplete), Marker::Incomplete);
    }

    #[test]
    fn the_marker_moves_only_when_the_change_succeeds() {
        let a = quick("20261210T100000.000Z");
        let b = quick("20261211T100000.000Z");
        let c = quick("20261212T100000.000Z");
        let markers = |change: &QuickSlotChange, current: &str| {
            let state = QuickSlotState {
                current: Some(current),
                pending: change.pending("ds3"),
            };
            [&a, &b, &c].map(|snapshot| state.marker(snapshot))
        };
        let mut change = QuickSlotChange::default();
        assert!(change.start("ds3", QuickSelection::Snapshot(b.id.clone())));
        assert_eq!(
            markers(&change, &a.id),
            [Marker::QuickSlot, Marker::Pending, Marker::Waiting]
        );
        // One change at a time.
        assert!(!change.start("ds3", QuickSelection::Snapshot(c.id.clone())));
        assert_eq!(change.pending("ds3"), Some(b.id.as_str()));
        // Other games aren't affected.
        assert_eq!(change.pending("er"), None);
        // Another kind of selection finishing doesn't end this one.
        change.finish("ds3", &QuickSelection::Newest);
        assert_eq!(change.pending("ds3"), Some(b.id.as_str()));

        // Failed: the core still has `a`.
        change.finish("ds3", &QuickSelection::Snapshot(b.id.clone()));
        assert_eq!(
            markers(&change, &a.id),
            [Marker::QuickSlot, Marker::Available, Marker::Available]
        );

        // Succeeded: the core now has `c`.
        assert!(change.start("ds3", QuickSelection::Snapshot(c.id.clone())));
        change.finish("ds3", &QuickSelection::Snapshot(c.id.clone()));
        assert_eq!(
            markers(&change, &c.id),
            [Marker::Available, Marker::Available, Marker::QuickSlot]
        );
    }

    #[test]
    fn a_stepper_change_blocks_marker_clicks_without_a_spinner() {
        let mut change = QuickSlotChange::default();
        assert!(change.start("ds3", QuickSelection::Older));
        assert!(change.busy("ds3"));
        assert!(!change.busy("er"));
        // No row is being made the quick slot, so no gutter spinner.
        assert_eq!(change.pending("ds3"), None);
        assert!(!change.start("ds3", QuickSelection::Snapshot("ds3/x".into())));
        // Another change's answer doesn't end this one.
        change.finish("ds3", &QuickSelection::Newer);
        assert!(change.busy("ds3"));
        change.finish("ds3", &QuickSelection::Older);
        assert!(!change.busy("ds3"));
    }

    #[test]
    fn columns_line_up_and_narrow_tables_drop_size_attempts_location_then_folder() {
        let all = columns(true);
        assert_eq!(
            all,
            [
                Column::Label,
                Column::Kind,
                Column::Folder,
                Column::Location,
                Column::When,
                Column::Attempts,
                Column::Size
            ]
        );
        let in_folder = columns(false);
        assert!(!in_folder.contains(&Column::Folder));
        assert!(in_folder.contains(&Column::Location));

        let wide = Layout::new(&all, Rangef::new(0.0, 900.0));
        assert_eq!(wide.gutter, Rangef::new(0.0, GUTTER));
        let shown: Vec<_> = wide.cells.iter().map(|(column, _)| *column).collect();
        assert_eq!(shown, all);
        // Cells follow each other left to right and end at the right edge.
        for pair in wide.cells.windows(2) {
            assert_eq!(pair[1].1.min, pair[0].1.max + GAP);
        }
        assert_eq!(wide.cells.last().unwrap().1.max + GAP, 900.0);

        let dropped = |columns: &[Column], width: f32| {
            let layout = Layout::new(columns, Rangef::new(0.0, width));
            let label = layout.cells[0].1.span();
            let shown: Vec<_> = layout.cells.into_iter().map(|(column, _)| column).collect();
            (shown, label)
        };
        // Label 140 + gutter 20 + gaps and fixed columns: 772 fits all.
        let (shown, label) = dropped(&all, 772.0);
        assert_eq!(shown, all);
        assert!(label >= MIN_LABEL);
        let (shown, label) = dropped(&all, 760.0);
        assert!(
            !shown.contains(&Column::Size)
                && shown.contains(&Column::Attempts)
                && shown.contains(&Column::Location)
                && shown.contains(&Column::Folder)
        );
        assert!(label >= MIN_LABEL);
        let (shown, label) = dropped(&all, 690.0);
        assert!(
            !shown.contains(&Column::Attempts)
                && shown.contains(&Column::Location)
                && shown.contains(&Column::Folder)
        );
        assert!(label >= MIN_LABEL);
        let (shown, label) = dropped(&all, 600.0);
        assert_eq!(
            shown,
            [Column::Label, Column::Kind, Column::Folder, Column::When]
        );
        assert!(label >= MIN_LABEL);
        let (shown, _) = dropped(&all, 420.0);
        assert_eq!(shown, [Column::Label, Column::Kind, Column::When]);

        // A folder view keeps Location after Size and Attempts are gone.
        let (shown, _) = dropped(&in_folder, 520.0);
        assert_eq!(
            shown,
            [Column::Label, Column::Kind, Column::Location, Column::When]
        );
    }

    #[test]
    fn incomplete_snapshots_say_why() {
        let mut broken = quick("20261212T100000.000Z");
        broken.warnings.push(SnapshotWarning::MissingArchive);
        assert!(incomplete_reason(&broken).contains("its archive is missing"));
        let unreadable = snapshot("x", None, None);
        assert!(incomplete_reason(&unreadable).contains("can't be read"));
    }

    /// Clicks at `pos` in a table of `snapshots` and returns what it reported.
    fn click(
        snapshots: &[SnapshotSummary],
        current: &str,
        pixels_per_point: f32,
        pos: egui::Pos2,
    ) -> Vec<TableEvent> {
        click_with(
            snapshots,
            current,
            pixels_per_point,
            pos,
            egui::PointerButton::Primary,
        )
    }

    /// Clicks `button` at `pos` and returns what the table reported.
    fn click_with(
        snapshots: &[SnapshotSummary],
        current: &str,
        pixels_per_point: f32,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) -> Vec<TableEvent> {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        let columns = columns(true);
        let quick = QuickSlotState {
            current: Some(current),
            pending: None,
        };
        let rows = rows(snapshots, quick, Sort::default(), &[]);
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut reported = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                reported = SnapshotTable {
                    rows: &rows,
                    columns: &columns,
                    sort: Sort::default(),
                    marker_icon: Icon::Flame,
                    selected: None,
                    reveal: None,
                    menu: MenuContext::default(),
                    keys: true,
                    rename: None,
                    follow: None,
                    move_menu: false,
                }
                .show(ui);
            });
            output.textures_delta.clear();
            reported
        };
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Default::default(),
        };
        let mut reported = frame(vec![egui::Event::PointerMoved(pos)]);
        reported.extend(frame(vec![button(true)]));
        reported.extend(frame(vec![button(false)]));
        reported.extend(frame(Vec::new()));
        reported
    }

    /// What a table test sets up: the selection and the label being edited.
    #[derive(Default)]
    struct Setup<'a> {
        selected: Option<&'a str>,
        selection: &'a [SnapshotSummary],
        rename: Option<InlineRename>,
    }

    /// Runs one frame per entry of `frames` over a table of `snapshots` and
    /// returns everything it reported, and the rename state after.
    fn run_frames(
        snapshots: &[SnapshotSummary],
        mut setup: Setup,
        frames: Vec<Vec<egui::Event>>,
    ) -> (Vec<TableEvent>, Option<InlineRename>) {
        let ctx = egui::Context::default();
        let columns = columns(true);
        let rows = rows(snapshots, QuickSlotState::default(), Sort::default(), &[]);
        let mut reported = Vec::new();
        let mut ended = None;
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                reported.extend(
                    SnapshotTable {
                        rows: &rows,
                        columns: &columns,
                        sort: Sort::default(),
                        marker_icon: Icon::Flame,
                        selected: setup.selected,
                        reveal: None,
                        menu: MenuContext {
                            selection: setup.selection,
                            ..MenuContext::default()
                        },
                        keys: true,
                        rename: setup.rename.as_mut(),
                        follow: None,
                        move_menu: false,
                    }
                    .show(ui),
                );
            });
            output.textures_delta.clear();
            // The window ends the rename when the editor reports it.
            if ended.is_none()
                && reported
                    .iter()
                    .any(|event| matches!(event, TableEvent::EndRename { .. }))
            {
                ended = setup.rename.take();
            }
        }
        (reported, ended.or(setup.rename))
    }

    /// A click at `pos` with `modifiers`, over the frames egui needs.
    fn click_frames(
        pos: egui::Pos2,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        times: usize,
    ) -> Vec<Vec<egui::Event>> {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        let mut frames = vec![vec![
            egui::Event::PointerMoved(pos),
            egui::Event::ModifiersChanged(modifiers),
        ]];
        for _ in 0..times {
            frames.push(vec![event(true)]);
            frames.push(vec![event(false)]);
        }
        frames.push(Vec::new());
        frames
    }

    fn key_frames(key: egui::Key) -> Vec<Vec<egui::Event>> {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        vec![vec![event(true)], vec![event(false)], Vec::new()]
    }

    /// Two rows under one day separator; `y` of the newer (first) row and
    /// the older (second).
    fn two_rows() -> ([SnapshotSummary; 2], f32, f32) {
        let newer = quick("20261210T120001.000Z");
        let older = quick("20261210T120000.000Z");
        let top = HEADER_HEIGHT + egui::Style::default().spacing.item_spacing.y;
        (
            [older, newer],
            top + ROW_HEIGHT * 1.5,
            top + ROW_HEIGHT * 2.5,
        )
    }

    #[test]
    fn ctrl_and_shift_clicks_toggle_and_extend_the_selection() {
        let (snapshots, newer_y, _) = two_rows();
        let newer = &snapshots[1].id;
        let clicks = [
            (egui::Modifiers::COMMAND, "toggle"),
            (egui::Modifiers::SHIFT, "extend"),
            (egui::Modifiers::NONE, "select"),
        ];
        for (modifiers, expected) in clicks {
            let (events, _) = run_frames(
                &snapshots,
                Setup::default(),
                click_frames(
                    pos2(200.0, newer_y),
                    egui::PointerButton::Primary,
                    modifiers,
                    1,
                ),
            );
            let got = match events.as_slice() {
                [TableEvent::Toggle(id)] if id == newer => "toggle",
                [TableEvent::Extend(id)] if id == newer => "extend",
                [TableEvent::Select(id)] if id == newer => "select",
                _ => "other",
            };
            assert_eq!(got, expected, "{modifiers:?}");
        }
    }

    #[test]
    fn a_right_click_inside_a_multi_selection_keeps_it() {
        let (snapshots, newer_y, _) = two_rows();
        let (events, _) = run_frames(
            &snapshots,
            Setup {
                selected: Some(&snapshots[0].id),
                selection: &snapshots,
                rename: None,
            },
            click_frames(
                pos2(200.0, newer_y),
                egui::PointerButton::Secondary,
                egui::Modifiers::NONE,
                1,
            ),
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TableEvent::Select(_))),
            "the selection stays for the menu to act on"
        );
    }

    #[test]
    fn double_clicking_the_label_starts_renaming_it() {
        let (snapshots, newer_y, _) = two_rows();
        let newer = &snapshots[1].id;
        let label_x = GUTTER + 40.0;
        let (events, _) = run_frames(
            &snapshots,
            Setup::default(),
            click_frames(
                pos2(label_x, newer_y),
                egui::PointerButton::Primary,
                egui::Modifiers::NONE,
                2,
            ),
        );
        assert!(events.iter().any(|event| matches!(
            event,
            TableEvent::Action(SnapshotAction::StartRename { id }) if id == newer
        )));
        // Double-clicking another column doesn't.
        let size_x = 650.0;
        let (events, _) = run_frames(
            &snapshots,
            Setup::default(),
            click_frames(
                pos2(size_x, newer_y),
                egui::PointerButton::Primary,
                egui::Modifiers::NONE,
                2,
            ),
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TableEvent::Action(_)))
        );
    }

    fn editing(id: &str) -> Setup<'_> {
        Setup {
            selected: Some(id),
            selection: &[],
            rename: Some(InlineRename::new("ds3", id, Some("Boss"), 0)),
        }
    }

    fn end_events(events: &[TableEvent]) -> Vec<bool> {
        events
            .iter()
            .filter_map(|event| match event {
                TableEvent::EndRename { cancelled } => Some(*cancelled),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_label_editor_starts_focused_and_enter_saves() {
        let (snapshots, _, _) = two_rows();
        let id = snapshots[1].id.clone();
        let mut frames = vec![Vec::new(), Vec::new()];
        frames.push(vec![egui::Event::Text("Margit".into())]);
        frames.extend(key_frames(egui::Key::Enter));
        let (events, rename) = run_frames(&snapshots, editing(&id), frames);
        assert_eq!(end_events(&events), [false]);
        // The text started selected, so typing replaced it.
        assert_eq!(rename.unwrap().draft, "Margit");
    }

    #[test]
    fn the_label_editor_cancels_on_escape_and_saves_on_click_away() {
        let (snapshots, _, older_y) = two_rows();
        let id = snapshots[1].id.clone();
        let mut frames = vec![Vec::new(), Vec::new()];
        frames.extend(key_frames(egui::Key::Escape));
        let (events, _) = run_frames(&snapshots, editing(&id), frames);
        assert_eq!(end_events(&events), [true]);

        let mut frames = vec![Vec::new(), Vec::new()];
        frames.extend(click_frames(
            pos2(200.0, older_y),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            1,
        ));
        let (events, _) = run_frames(&snapshots, editing(&id), frames);
        assert_eq!(end_events(&events), [false]);
    }

    #[test]
    fn a_gutter_click_makes_the_quick_slot_without_selecting_the_row() {
        let newer = quick("20261210T120001.000Z");
        let older = quick("20261210T120000.000Z");
        let snapshots = [older.clone(), newer.clone()];
        // Header, then a day separator, then the newer row.
        let row_y =
            HEADER_HEIGHT + egui::Style::default().spacing.item_spacing.y + ROW_HEIGHT * 1.5;
        for pixels_per_point in [1.0, 1.5] {
            let events = click(
                &snapshots,
                &older.id,
                pixels_per_point,
                pos2(GUTTER / 2.0, row_y),
            );
            assert!(
                matches!(
                    events.as_slice(),
                    [TableEvent::Action(SnapshotAction::MakeQuickSlot { id })] if *id == newer.id
                ),
                "at {pixels_per_point}"
            );

            let events = click(&snapshots, &older.id, pixels_per_point, pos2(200.0, row_y));
            assert!(
                matches!(events.as_slice(), [TableEvent::Select(id)] if *id == newer.id),
                "at {pixels_per_point}"
            );

            // The quick slot's own marker doesn't ask again.
            let events = click(
                &snapshots,
                &newer.id,
                pixels_per_point,
                pos2(GUTTER / 2.0, row_y),
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, TableEvent::Action(_))),
                "at {pixels_per_point}"
            );
        }
    }

    #[test]
    fn a_right_click_selects_the_row() {
        let newer = quick("20261210T120001.000Z");
        let older = quick("20261210T120000.000Z");
        let snapshots = [older.clone(), newer.clone()];
        let row_y =
            HEADER_HEIGHT + egui::Style::default().spacing.item_spacing.y + ROW_HEIGHT * 1.5;
        let events = click_with(
            &snapshots,
            &older.id,
            1.0,
            pos2(200.0, row_y),
            egui::PointerButton::Secondary,
        );
        assert!(matches!(events.as_slice(), [TableEvent::Select(id)] if *id == newer.id));
    }

    #[test]
    fn clicking_a_column_header_sorts_by_that_column() {
        let snapshots = [quick("20261210T120000.000Z")];
        // The Label header starts right after the marker gutter.
        let header_pos = pos2(GUTTER + 20.0, HEADER_HEIGHT / 2.0);
        let events = click(&snapshots, &snapshots[0].id, 1.0, header_pos);
        assert!(matches!(
            events.as_slice(),
            [TableEvent::Sort(Sort {
                column: Column::Label,
                descending: false,
            })]
        ));
    }

    fn trash_entry(
        id: &str,
        kind: Option<SnapshotKind>,
        trashed_at: Option<&str>,
        expires_at: Option<&str>,
    ) -> TrashEntry {
        TrashEntry {
            summary: snapshot(id, None, kind),
            trashed_at: trashed_at.map(str::to_owned),
            expires_at: expires_at.map(str::to_owned),
        }
    }

    #[test]
    fn trash_columns_drop_size_then_expires_at_narrow_widths() {
        let cols = trash_columns();
        assert_eq!(
            cols,
            [
                Column::Label,
                Column::Kind,
                Column::Deleted,
                Column::Expires,
                Column::Size,
            ]
        );
        let wide = Layout::new(&cols, Rangef::new(0.0, 800.0));
        let shown: Vec<_> = wide.cells.iter().map(|(c, _)| *c).collect();
        assert_eq!(shown, cols);

        let mid = Layout::new(&cols, Rangef::new(0.0, 500.0));
        let shown: Vec<_> = mid.cells.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            shown,
            [
                Column::Label,
                Column::Kind,
                Column::Deleted,
                Column::Expires
            ]
        );

        let narrow = Layout::new(&cols, Rangef::new(0.0, 400.0));
        let shown: Vec<_> = narrow.cells.iter().map(|(c, _)| *c).collect();
        assert_eq!(shown, [Column::Label, Column::Kind, Column::Deleted]);
    }

    #[test]
    fn trash_rows_sort_by_deleted_and_expires_with_unknown_and_never_last() {
        let default = Sort::trash_default();
        assert_eq!(default.column, Column::Deleted);
        assert!(default.descending);
        assert!(default.separates_days());
        assert!(!Sort::default_for(Column::Expires).descending);
        assert!(!Sort::default_for(Column::Expires).separates_days());

        let entries = [
            trash_entry(
                "20261201T100000.000Z",
                Some(SnapshotKind::Quick),
                Some("2026-12-05T10:00:00Z"),
                None,
            ),
            trash_entry(
                "20261202T100000.000Z",
                Some(SnapshotKind::Manual),
                Some("2026-12-10T10:00:00Z"),
                None,
            ),
            trash_entry("20261203T100000.000Z", Some(SnapshotKind::Auto), None, None),
        ];
        let ghosts = HashSet::new();

        // Deleted newest first, unknown last.
        let desc: Vec<_> = trash_rows(&entries, Some(30), &ghosts, Sort::trash_default())
            .iter()
            .map(|row| row.snapshot.id.as_str())
            .collect();
        assert_eq!(
            desc,
            [
                "ds3/20261202T100000.000Z",
                "ds3/20261201T100000.000Z",
                "ds3/20261203T100000.000Z",
            ]
        );

        // Deleted oldest first, unknown still last.
        let asc: Vec<_> = trash_rows(
            &entries,
            Some(30),
            &ghosts,
            Sort::trash_default().toggle(Column::Deleted),
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            asc,
            [
                "ds3/20261201T100000.000Z",
                "ds3/20261202T100000.000Z",
                "ds3/20261203T100000.000Z",
            ]
        );

        // Expires soonest first (earlier deleted expires sooner), unknown last.
        let exp_asc: Vec<_> = trash_rows(
            &entries,
            Some(30),
            &ghosts,
            Sort::default_for(Column::Expires),
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            exp_asc,
            [
                "ds3/20261201T100000.000Z",
                "ds3/20261202T100000.000Z",
                "ds3/20261203T100000.000Z",
            ]
        );

        // Expires reversed: latest first, unknown still last.
        let exp_desc: Vec<_> = trash_rows(
            &entries,
            Some(30),
            &ghosts,
            Sort::default_for(Column::Expires).toggle(Column::Expires),
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            exp_desc,
            [
                "ds3/20261202T100000.000Z",
                "ds3/20261201T100000.000Z",
                "ds3/20261203T100000.000Z",
            ]
        );

        // Retention 0: nothing expires; ties break by Deleted newest first.
        let never: Vec<_> = trash_rows(
            &entries,
            Some(0),
            &ghosts,
            Sort::default_for(Column::Expires),
        )
        .iter()
        .map(|row| (row.snapshot.id.as_str(), row.expires_at))
        .collect();
        assert_eq!(
            never,
            [
                ("ds3/20261202T100000.000Z", None),
                ("ds3/20261201T100000.000Z", None),
                ("ds3/20261203T100000.000Z", None),
            ]
        );
    }

    #[test]
    fn trash_expires_at_recomputes_from_retention_and_falls_back_when_unloaded() {
        let entry = trash_entry(
            "20261201T100000.000Z",
            Some(SnapshotKind::Quick),
            Some("2026-12-01T10:00:00Z"),
            Some("2026-12-31T10:00:00Z"),
        );
        assert_eq!(trash_expires_at(&entry, Some(0)), None);
        assert_eq!(
            trash_expires_at(&entry, Some(7)),
            parse_rfc3339("2026-12-08T10:00:00Z")
        );
        assert_eq!(
            trash_expires_at(&entry, None),
            parse_rfc3339("2026-12-31T10:00:00Z")
        );
        let no_date = trash_entry(
            "20261201T100000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
        );
        assert_eq!(trash_expires_at(&no_date, Some(30)), None);
    }

    #[test]
    fn expires_label_formats_never_unknown_soon_and_relative_durations() {
        let now = parse_rfc3339("2026-12-13T12:00:00Z").unwrap();
        assert_eq!(expires_label(Some(now), now, true), "Never");
        assert_eq!(expires_label(None, now, true), "Never");
        assert_eq!(expires_label(None, now, false), "—");
        assert_eq!(expires_label(Some(now), now, false), "Soon");
        assert_eq!(
            expires_label(Some(now - chrono::Duration::hours(2)), now, false),
            "Soon"
        );
        assert_eq!(
            expires_label(Some(now + chrono::Duration::seconds(30)), now, false),
            "in 1 min"
        );
        assert_eq!(
            expires_label(Some(now + chrono::Duration::minutes(15)), now, false),
            "in 15 min"
        );
        assert_eq!(
            expires_label(Some(now + chrono::Duration::hours(5)), now, false),
            "in 5 h"
        );
        assert_eq!(
            expires_label(Some(now + chrono::Duration::hours(24)), now, false),
            "in 1 day"
        );
        assert_eq!(
            expires_label(
                Some(now + chrono::Duration::days(30) - chrono::Duration::seconds(10)),
                now,
                false
            ),
            "in 30 days"
        );
        assert_eq!(
            expires_label(Some(now + chrono::Duration::days(10)), now, false),
            "in 10 days"
        );
    }

    #[test]
    fn trash_rows_assign_ghost_marker_to_former_quick_slot_and_warning_to_incomplete() {
        let ghost = trash_entry(
            "20261210T120000.000Z",
            Some(SnapshotKind::Quick),
            Some("2026-12-12T10:00:00Z"),
            None,
        );
        let plain = trash_entry(
            "20261210T110000.000Z",
            Some(SnapshotKind::Manual),
            Some("2026-12-12T09:00:00Z"),
            None,
        );
        let broken = trash_entry(
            "20261210T100000.000Z",
            None,
            Some("2026-12-12T08:00:00Z"),
            None,
        );
        let ghosts = HashSet::from([ghost.summary.id.clone(), broken.summary.id.clone()]);
        let entries = [ghost, plain, broken];
        let rows = trash_rows(&entries, Some(30), &ghosts, Sort::trash_default());
        assert_eq!(
            rows.iter().map(|row| row.marker).collect::<Vec<_>>(),
            [Marker::GhostQuickSlot, Marker::None, Marker::Incomplete]
        );
    }

    fn click_trash(
        entries: &[TrashEntry],
        ghosts: &HashSet<String>,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) -> Vec<TrashTableEvent> {
        let ctx = egui::Context::default();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut reported = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                reported = TrashTable {
                    entries,
                    sort: Sort::trash_default(),
                    trash_days: Some(30),
                    ghost_quick_slots: ghosts,
                    marker_icon: Icon::Flame,
                    selected: None,
                    reveal: None,
                    writing: false,
                    keys: true,
                }
                .show(ui);
            });
            output.textures_delta.clear();
            reported
        };
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Default::default(),
        };
        let mut reported = frame(vec![egui::Event::PointerMoved(pos)]);
        reported.extend(frame(vec![click(true)]));
        reported.extend(frame(vec![click(false)]));
        reported.extend(frame(Vec::new()));
        reported
    }

    #[test]
    fn trash_table_selects_rows_sorts_headers_and_never_makes_quick_slot_on_gutter_click() {
        let entry = trash_entry(
            "20261210T120000.000Z",
            Some(SnapshotKind::Quick),
            Some("2026-12-12T10:00:00Z"),
            None,
        );
        let ghosts = HashSet::from([entry.summary.id.clone()]);
        let entries = [entry.clone()];
        let row_y =
            HEADER_HEIGHT + egui::Style::default().spacing.item_spacing.y + ROW_HEIGHT * 1.5;

        // Clicking the row selects it.
        let events = click_trash(
            &entries,
            &ghosts,
            pos2(200.0, row_y),
            egui::PointerButton::Primary,
        );
        assert_eq!(events, [TrashTableEvent::Select(entry.summary.id.clone())]);

        // Right-clicking selects the row without firing an immediate action.
        let events = click_trash(
            &entries,
            &ghosts,
            pos2(200.0, row_y),
            egui::PointerButton::Secondary,
        );
        assert_eq!(events, [TrashTableEvent::Select(entry.summary.id.clone())]);

        // Clicking the ghost quick-slot marker does not fire any action.
        let events = click_trash(
            &entries,
            &ghosts,
            pos2(GUTTER / 2.0, row_y),
            egui::PointerButton::Primary,
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TrashTableEvent::Action(_)))
        );

        // Clicking the Label header sorts by Label ascending.
        let events = click_trash(
            &entries,
            &ghosts,
            pos2(GUTTER + 20.0, HEADER_HEIGHT / 2.0),
            egui::PointerButton::Primary,
        );
        assert_eq!(
            events,
            [TrashTableEvent::Sort(Sort {
                column: Column::Label,
                descending: false,
            })]
        );
    }
}
