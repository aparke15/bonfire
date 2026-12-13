//! The snapshot table: one row per snapshot, in columns, with the quick slot
//! marker in a gutter on the left and day separators between days.
//!
//! The pieces later changes build on:
//! - [`Row`] and [`rows`]: the row model, sorted by a [`Sort`].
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
    format::{kind_name, kind_title, when as absolute_when},
    selection::InlineRename,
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
    types::{FolderInfo, QuickSelection, SnapshotSummary, SnapshotWarning},
};
use std::cmp::Ordering;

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
    When,
    Size,
}

impl Column {
    fn title(self) -> &'static str {
        match self {
            Column::Label => "Label",
            Column::Kind => "Kind",
            Column::Folder => "Folder",
            Column::When => "When",
            Column::Size => "Size",
        }
    }

    /// Fixed width in points; the label takes what's left.
    fn width(self) -> Option<f32> {
        match self {
            Column::Label => None,
            Column::Kind => Some(72.0),
            Column::Folder => Some(120.0),
            Column::When => Some(112.0),
            Column::Size => Some(64.0),
        }
    }

    fn right_aligned(self) -> bool {
        self == Column::Size
    }

    /// Narrow tables drop columns in this order, lowest first. `None` stays.
    fn drop_order(self) -> Option<u8> {
        match self {
            Column::Size => Some(0),
            Column::Folder => Some(1),
            _ => None,
        }
    }

    /// Direction on first click: newest/largest first for When and Size; A→Z
    /// (or meaning/folder order) for text columns.
    fn default_descending(self) -> bool {
        matches!(self, Column::When | Column::Size)
    }

    fn from_config_name(name: &str) -> Option<Self> {
        match name {
            "label" => Some(Column::Label),
            "kind" => Some(Column::Kind),
            "folder" => Some(Column::Folder),
            "when" => Some(Column::When),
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
    columns.extend([Column::When, Column::Size]);
    columns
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
            (Column::When, false) => "when.asc",
            (Column::When, true) => "when.desc",
            (Column::Size, false) => "size.asc",
            (Column::Size, true) => "size.desc",
        }
    }

    /// Day separators only make sense when rows are in time order.
    fn separates_days(self) -> bool {
        self.column == Column::When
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
/// - When: creation time (or ID timestamp); unknown times last in both directions.
/// - Size: archive size; unknown sizes last in both directions.
/// - Ties: When (newest first, unknown last), then snapshot ID.
pub(super) fn compare_rows(sort: Sort, folder_order: &[FolderInfo], a: &Row, b: &Row) -> Ordering {
    let orient = |ord: Ordering| if sort.descending { ord.reverse() } else { ord };
    let primary = match sort.column {
        Column::Label => match (clean_label(a.snapshot), clean_label(b.snapshot)) {
            (Some(al), Some(bl)) => orient(compare_natural_ci(al, bl)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        Column::Kind => orient(kind_rank(a.snapshot.kind).cmp(&kind_rank(b.snapshot.kind))),
        Column::Folder => match (a.snapshot.folder.as_deref(), b.snapshot.folder.as_deref()) {
            (Some(af), Some(bf)) => {
                let pos = |name: &str| {
                    folder_order
                        .iter()
                        .position(|folder| same_folder_name(&folder.name, name))
                };
                let ord = match (pos(af), pos(bf)) {
                    (Some(ia), Some(ib)) => ia.cmp(&ib),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => compare_natural_ci(af, bf),
                };
                orient(ord)
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        Column::When => match (a.time, b.time) {
            (Some(at), Some(bt)) => orient(at.cmp(&bt)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        Column::Size => match (a.snapshot.archive_size, b.snapshot.archive_size) {
            (Some(asize), Some(bsize)) => orient(asize.cmp(&bsize)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
    };
    // Ties: newest first (unknown times last), then by ID, so rows never shuffle.
    primary
        .then_with(|| a.time.is_none().cmp(&b.time.is_none()))
        .then_with(|| b.time.cmp(&a.time))
        .then_with(|| b.snapshot.id.cmp(&a.snapshot.id))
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
    pub marker: Marker,
}

/// The rows for `snapshots`, in `sort` order.
pub(super) fn rows<'a>(
    snapshots: &'a [SnapshotSummary],
    quick: QuickSlotState<'_>,
    sort: Sort,
    folder_order: &[FolderInfo],
) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = snapshots
        .iter()
        .map(|snapshot| Row {
            snapshot,
            time: created(snapshot),
            marker: quick.marker(snapshot),
        })
        .collect();
    rows.sort_by(|a, b| sort.compare(folder_order, a, b));
    rows
}

/// Local creation time of `snapshot`, from `created_at` or its ID timestamp.
pub(super) fn local_created(snapshot: &SnapshotSummary) -> Option<NaiveDateTime> {
    created(snapshot).map(|at| at.with_timezone(&Local).naive_local())
}

/// Case-insensitive substring match over label, folder, kind and date.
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
    /// The snapshots in view, already filtered.
    pub snapshots: &'a [SnapshotSummary],
    pub columns: &'a [Column],
    pub sort: Sort,
    pub quick: QuickSlotState<'a>,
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
    /// True when the text filter is active, for the empty-state message.
    pub filtered: bool,
}

/// Whether Shift+F10 or the Menu key asks for the selected row's menu.
fn menu_key_pressed(ui: &Ui) -> bool {
    ui.input_mut(|input| {
        input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10)
            || input.consume_key(egui::Modifiers::NONE, egui::Key::Menu)
    })
}

impl SnapshotTable<'_> {
    pub fn show(mut self, ui: &mut Ui) -> Vec<TableEvent> {
        let mut rename = self.rename.take();
        let tokens = theme::tokens(ui.ctx());
        let mut events = Vec::new();
        let rows = rows(self.snapshots, self.quick, self.sort, self.menu.folders);
        let now = Local::now().naive_local();
        let local = |row: &Row| row.time.map(|at| at.with_timezone(&Local).naive_local());
        let days: Vec<_> = rows
            .iter()
            .map(|row| local(row).map(|at| at.date()))
            .collect();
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
            ui.add_space(8.0);
            let empty = if self.filtered {
                "No snapshots match the filter."
            } else {
                "No snapshots to show."
            };
            ui.label(egui::RichText::new(empty).color(tokens.dim));
            return events;
        }

        egui::ScrollArea::vertical()
            .id_salt("snapshot_table")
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
                            local(&rows[row]),
                            now,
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

    fn header(&self, ui: &mut Ui, layout: &Layout, tokens: &Tokens, events: &mut Vec<TableEvent>) {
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
                events.push(TableEvent::Sort(self.sort.toggle(column)));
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
        now: NaiveDateTime,
        under_separator: bool,
        keys: RowKeys,
        tokens: &Tokens,
        events: &mut Vec<TableEvent>,
    ) {
        let RowKeys {
            open_menu,
            open_move,
            rename,
        } = keys;
        let snapshot = row.snapshot;
        let id = ui.scope_id().with(("snapshot_row", &snapshot.id));
        let primary = self.selected == Some(snapshot.id.as_str());
        let selected = primary
            || self
                .menu
                .selection
                .iter()
                .any(|selected| selected.id == snapshot.id);

        let label = snapshot
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned);
        let kind = kind_name(snapshot);
        let folder = snapshot.folder.clone();
        let when = at.map_or_else(
            || absolute_when(snapshot),
            |at| when_label(at, now, under_separator),
        );
        let description = row_description(row, &when);

        // The row first, then the gutter on top: a gutter click is not also
        // a row click.
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &description));
        if selected {
            ui.painter()
                .rect_filled(rect, 0.0, tokens.surfaces.selection);
            // Among several, the one the details and single actions use.
            if primary && self.menu.selection.len() > 1 {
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
                        unlabelled_title(snapshot, at, now, under_separator),
                        None,
                        tokens.dim,
                    ),
                },
                Column::Kind => (kind.to_owned(), None, tokens.body),
                Column::Folder => match &folder {
                    Some(folder) => (folder.clone(), Some(folder.clone()), tokens.body),
                    None => (String::new(), None, tokens.dim),
                },
                // Absolute on hover, always.
                Column::When => (when.clone(), Some(absolute_when(snapshot)), tokens.body),
                Column::Size => (size_label(snapshot.archive_size), None, tokens.dim),
            };
            let elided = cell_text(ui, cell, &text, color, column.right_aligned());
            let explains = column == Column::When || elided;
            if explains && pointer.is_some_and(|pointer| cell.contains(pointer)) {
                tooltip = full;
            }
        }
        let target = MenuTarget {
            snapshot,
            quick_slot: row.marker == Marker::QuickSlot,
            context: self.menu,
        };
        let modifiers = ui.input(|input| input.modifiers);
        if response.clicked() {
            events.push(if modifiers.command {
                TableEvent::Toggle(snapshot.id.clone())
            } else if modifiers.shift {
                TableEvent::Extend(snapshot.id.clone())
            } else {
                TableEvent::Select(snapshot.id.clone())
            });
        } else if response.secondary_clicked() && !selected {
            // Right-click selects the row, then opens its menu; inside a
            // multi-selection the menu acts on all of it.
            events.push(TableEvent::Select(snapshot.id.clone()));
        }
        // Double-clicking the label renames it.
        if response.double_clicked()
            && !modifiers.any()
            && rename.is_none()
            && label_cell
                .zip(response.interact_pointer_pos())
                .is_some_and(|(cell, pointer)| cell.contains(pointer))
            && snapshot_menu::state(&target, snapshot_menu::Item::Rename)
                == snapshot_menu::State::Enabled
        {
            events.push(TableEvent::Action(SnapshotAction::StartRename {
                id: snapshot.id.clone(),
            }));
        }
        if let (Some(rename), Some(cell)) = (rename, label_cell) {
            label_editor(ui, cell, id, rename, events);
        }

        let gutter = Rect::from_x_y_ranges(layout.gutter, rect.y_range());
        if let Some(action) = marker_gutter(ui, gutter, id, row, self.marker_icon, tokens) {
            events.push(TableEvent::Action(action));
        }

        let more_clicked =
            show_more && more_button(ui, more_rect, id, selected, menu_open, tokens).clicked();
        if open_menu || open_move {
            // Arrow keys move from the row into its menu.
            response.request_focus();
        }
        if let Some(action) = self.row_menu(&response, menu, open_menu, more_clicked, &target) {
            events.push(TableEvent::Action(action));
        }
        // Move to on its own, opened at the row by the M key.
        if let Some(action) = Popup::menu(&response)
            .id(id.with("move_menu"))
            .open_memory(open_move.then_some(SetOpenCommand::Bool(true)))
            .align(RectAlign::BOTTOM_START)
            .accessible_name("Move to")
            .show(|ui| move_menu(ui, &target))
            .and_then(|shown| shown.inner)
        {
            events.push(TableEvent::Action(action));
        }
        if let Some(tooltip) = tooltip {
            response.on_hover_text_at_pointer(tooltip);
        }
    }

    /// The row's menu: at the pointer when right-clicked, otherwise under the
    /// row, lined up with its `⋯`.
    fn row_menu(
        &self,
        row: &egui::Response,
        menu: Id,
        open_menu: bool,
        more_clicked: bool,
        target: &MenuTarget,
    ) -> Option<SnapshotAction> {
        let open = if row.secondary_clicked() || open_menu {
            Some(SetOpenCommand::Bool(true))
        } else if more_clicked {
            Some(SetOpenCommand::Toggle)
        } else {
            None
        };
        let at_pointer = row.secondary_clicked()
            || (open.is_none() && Popup::position_of_id(&row.ctx, menu).is_some());
        let popup = Popup::menu(row).id(menu).open_memory(open);
        let popup = if at_pointer {
            popup.anchor(PopupAnchor::PointerFixed)
        } else {
            popup.align(RectAlign::BOTTOM_END)
        };
        popup
            .accessible_name("Snapshot actions")
            .show(|ui| snapshot_menu(ui, target))
            .and_then(|shown| shown.inner)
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
    events: &mut Vec<TableEvent>,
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
        events.push(TableEvent::EndRename { cancelled });
    }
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
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, clickable, label));
    match row.marker {
        Marker::QuickSlot => icons::paint(ui.painter(), glyph, icon, tokens.accent),
        Marker::Pending => Spinner::new()
            .size(MARKER - 2.0)
            .color(tokens.accent)
            .paint_at(ui, glyph),
        Marker::Incomplete => icons::paint_toned(ui, glyph, Icon::Warning, Tone::Warn),
        Marker::Available | Marker::Waiting => {
            if response.hovered() {
                let faint = tokens.dim.gamma_multiply(0.6);
                icons::paint(ui.painter(), glyph, icon, faint);
            }
        }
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
    parts.push(when.to_owned());
    match row.marker {
        Marker::QuickSlot => parts.push("quick slot".to_owned()),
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
    fn a_separator_starts_each_new_day() {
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
    }

    #[test]
    fn no_separators_unless_sorted_by_time() {
        let tue = Some(date(2026, 12, 8));
        assert_eq!(lines(&[tue, tue], false), [Line::Row(0), Line::Row(1)]);
        assert!(lines(&[], true).is_empty());
        assert!(Sort::default().separates_days());
        let by_label = Sort {
            column: Column::Label,
            descending: false,
        };
        assert!(!by_label.separates_days());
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
    fn times_today_are_relative() {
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
    fn earlier_times_are_absolute() {
        let now = at(2026, 12, 12, 0, 5);
        let yesterday = at(2026, 12, 11, 23, 50);
        // The separator already names the day.
        assert_eq!(when_label(yesterday, now, true), "23:50");
        assert_eq!(when_label(yesterday, now, false), "11 Dec 23:50");
        assert_eq!(when_label(at(2025, 3, 2, 9, 0), now, false), "2 Mar 2025");
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(size_label(None), "—");
        assert_eq!(size_label(Some(512)), "512 B");
        assert_eq!(size_label(Some(1536)), "1.5 KB");
        assert_eq!(size_label(Some(48 * 1024)), "48 KB");
        assert_eq!(size_label(Some(12 * 1024 * 1024 / 10)), "1.2 MB");
    }

    #[test]
    fn rows_are_newest_first_by_metadata_or_id() {
        let snapshots = [
            // Older by its metadata than its ID says.
            snapshot(
                "20261212T100000.000Z",
                Some("2026-12-01T10:00:00Z"),
                Some(SnapshotKind::Manual),
            ),
            quick("20261210T100000.000Z"),
            quick("20261210T100000.000Z-01"),
            snapshot("not-a-timestamp", None, None),
        ];
        let ids: Vec<_> = rows(&snapshots, QuickSlotState::default(), Sort::default(), &[])
            .iter()
            .map(|row| row.snapshot.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "ds3/20261210T100000.000Z-01",
                "ds3/20261210T100000.000Z",
                "ds3/20261212T100000.000Z",
                "ds3/not-a-timestamp",
            ]
        );
        let oldest_first = Sort {
            descending: false,
            ..Sort::default()
        };
        let ids: Vec<_> = rows(&snapshots, QuickSlotState::default(), oldest_first, &[])
            .iter()
            .map(|row| row.snapshot.id.as_str())
            .collect();
        assert_eq!(ids[0], "ds3/20261212T100000.000Z");
        assert_eq!(ids[3], "ds3/not-a-timestamp");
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
    fn label_sort_uses_natural_order_unlabelled_last_and_breaks_ties() {
        let mut a10 = quick("20261210T100000.000Z");
        a10.label = Some("Attempt 10".into());
        let mut a2_older = quick("20261210T090000.000Z");
        a2_older.label = Some("attempt 2".into());
        let mut a2_newer = quick("20261210T110000.000Z");
        a2_newer.label = Some("Attempt 2".into());
        let unlabelled = quick("20261212T120000.000Z");
        let mut blank = quick("20261211T120000.000Z");
        blank.label = Some("   ".into());

        let snapshots = [a10, a2_older, a2_newer, unlabelled, blank];

        let asc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Label),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            asc,
            [
                // Ties on "Attempt 2" break newest first.
                "ds3/20261210T110000.000Z",
                "ds3/20261210T090000.000Z",
                "ds3/20261210T100000.000Z",
                // Unlabelled (and blank) last, newest first.
                "ds3/20261212T120000.000Z",
                "ds3/20261211T120000.000Z",
            ]
        );

        let desc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Label).toggle(Column::Label),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            desc,
            [
                "ds3/20261210T100000.000Z",
                "ds3/20261210T110000.000Z",
                "ds3/20261210T090000.000Z",
                // Unlabelled still last when reversed.
                "ds3/20261212T120000.000Z",
                "ds3/20261211T120000.000Z",
            ]
        );
    }

    #[test]
    fn kind_sort_follows_meaning_order_and_breaks_ties() {
        let snapshots = [
            snapshot("20261210T100000.000Z", None, None),
            snapshot("20261210T100001.000Z", None, Some(SnapshotKind::Safety)),
            snapshot("20261210T100002.000Z", None, Some(SnapshotKind::Auto)),
            snapshot("20261210T100003.000Z", None, Some(SnapshotKind::Quick)),
            snapshot("20261210T100004.000Z", None, Some(SnapshotKind::Manual)),
            snapshot("20261210T100004.000Z-01", None, Some(SnapshotKind::Manual)),
        ];

        let asc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Kind),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            asc,
            [
                "ds3/20261210T100004.000Z-01",
                "ds3/20261210T100004.000Z",
                "ds3/20261210T100003.000Z",
                "ds3/20261210T100002.000Z",
                "ds3/20261210T100001.000Z",
                "ds3/20261210T100000.000Z",
            ]
        );

        let desc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Kind).toggle(Column::Kind),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            desc,
            [
                "ds3/20261210T100000.000Z",
                "ds3/20261210T100001.000Z",
                "ds3/20261210T100002.000Z",
                "ds3/20261210T100003.000Z",
                "ds3/20261210T100004.000Z-01",
                "ds3/20261210T100004.000Z",
            ]
        );
    }

    #[test]
    fn folder_sort_follows_user_folder_order_with_unfiled_last() {
        let folders = [
            FolderInfo {
                name: "Bosses".into(),
                snapshot_count: 1,
            },
            FolderInfo {
                name: "Any%".into(),
                snapshot_count: 1,
            },
        ];
        let mut any = quick("20261210T100000.000Z");
        any.folder = Some("any%".into());
        let mut bosses = quick("20261210T090000.000Z");
        bosses.folder = Some("Bosses".into());
        let mut extra = quick("20261210T110000.000Z");
        extra.folder = Some("Other".into());
        let unfiled = quick("20261212T120000.000Z");

        let snapshots = [any, bosses, extra, unfiled];

        let asc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Folder),
            &folders,
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            asc,
            [
                "ds3/20261210T090000.000Z", // Bosses (index 0)
                "ds3/20261210T100000.000Z", // Any% (index 1)
                "ds3/20261210T110000.000Z", // Other (unlisted)
                "ds3/20261212T120000.000Z", // Unfiled last
            ]
        );

        let desc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Folder).toggle(Column::Folder),
            &folders,
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            desc,
            [
                "ds3/20261210T110000.000Z", // Other
                "ds3/20261210T100000.000Z", // Any%
                "ds3/20261210T090000.000Z", // Bosses
                "ds3/20261212T120000.000Z", // Unfiled still last
            ]
        );
    }

    #[test]
    fn size_sort_defaults_largest_first_with_unknown_last() {
        let mut small = quick("20261210T100000.000Z");
        small.archive_size = Some(100);
        let mut big = quick("20261210T090000.000Z");
        big.archive_size = Some(5000);
        let unknown = quick("20261212T120000.000Z");
        let snapshots = [small, big, unknown];

        let desc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Size),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            desc,
            [
                "ds3/20261210T090000.000Z",
                "ds3/20261210T100000.000Z",
                "ds3/20261212T120000.000Z",
            ]
        );

        let asc: Vec<_> = rows(
            &snapshots,
            QuickSlotState::default(),
            Sort::default_for(Column::Size).toggle(Column::Size),
            &[],
        )
        .iter()
        .map(|row| row.snapshot.id.as_str())
        .collect();
        assert_eq!(
            asc,
            [
                "ds3/20261210T100000.000Z",
                "ds3/20261210T090000.000Z",
                "ds3/20261212T120000.000Z",
            ]
        );
    }

    #[test]
    fn sort_config_round_trips_and_unknown_values_fall_back_to_when_desc() {
        for column in [
            Column::Label,
            Column::Kind,
            Column::Folder,
            Column::When,
            Column::Size,
        ] {
            for descending in [false, true] {
                let sort = Sort { column, descending };
                assert_eq!(Sort::from_config(sort.as_config()), sort);
            }
        }
        for unknown in [
            "",
            "when",
            "location.asc",
            "attempts.desc",
            "label.up",
            "nope",
        ] {
            assert_eq!(Sort::from_config(unknown), Sort::default(), "{unknown}");
        }
    }

    #[test]
    fn sort_toggle_uses_column_default_on_first_click_and_reverses_on_second() {
        let initial = Sort::default(); // when.desc
        assert_eq!(
            initial.toggle(Column::When),
            Sort {
                column: Column::When,
                descending: false,
            }
        );
        let by_label = initial.toggle(Column::Label);
        assert_eq!(
            by_label,
            Sort {
                column: Column::Label,
                descending: false,
            }
        );
        assert_eq!(
            by_label.toggle(Column::Label),
            Sort {
                column: Column::Label,
                descending: true,
            }
        );
        assert_eq!(
            by_label.toggle(Column::Size),
            Sort {
                column: Column::Size,
                descending: true,
            }
        );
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
        let local_at = Some(at(2026, 12, 11, 14, 21));

        for query in [
            "",
            "   ",
            "MARGIT",
            "fog gate",
            "bosses",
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
    fn columns_line_up_and_narrow_tables_drop_size_then_folder() {
        let all = columns(true);
        assert_eq!(
            all,
            [
                Column::Label,
                Column::Kind,
                Column::Folder,
                Column::When,
                Column::Size
            ]
        );
        assert!(!columns(false).contains(&Column::Folder));

        let wide = Layout::new(&all, Rangef::new(0.0, 800.0));
        assert_eq!(wide.gutter, Rangef::new(0.0, GUTTER));
        let shown: Vec<_> = wide.cells.iter().map(|(column, _)| *column).collect();
        assert_eq!(shown, all);
        // Cells follow each other left to right and end at the right edge.
        for pair in wide.cells.windows(2) {
            assert_eq!(pair[1].1.min, pair[0].1.max + GAP);
        }
        assert_eq!(wide.cells.last().unwrap().1.max + GAP, 800.0);

        let dropped = |width: f32| {
            let layout = Layout::new(&all, Rangef::new(0.0, width));
            let label = layout.cells[0].1.span();
            let shown: Vec<_> = layout.cells.into_iter().map(|(column, _)| column).collect();
            (shown, label)
        };
        let (shown, label) = dropped(520.0);
        assert!(!shown.contains(&Column::Size) && shown.contains(&Column::Folder));
        assert!(label >= MIN_LABEL);
        let (shown, _) = dropped(420.0);
        assert_eq!(shown, [Column::Label, Column::Kind, Column::When]);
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
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut reported = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                reported = SnapshotTable {
                    snapshots,
                    columns: &columns,
                    sort: Sort::default(),
                    quick: QuickSlotState {
                        current: Some(current),
                        pending: None,
                    },
                    marker_icon: Icon::Flame,
                    selected: None,
                    reveal: None,
                    menu: MenuContext::default(),
                    keys: true,
                    rename: None,
                    follow: None,
                    move_menu: false,
                    filtered: false,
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
                        snapshots,
                        columns: &columns,
                        sort: Sort::default(),
                        quick: QuickSlotState::default(),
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
                        filtered: false,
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
}
