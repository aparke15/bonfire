//! How snapshots and times are written in the window.

use chrono::{DateTime, Local, NaiveDate};
use savecore::{snapshot::SnapshotKind, types::SnapshotSummary};

/// Creation time in local time, or the ID for snapshots without metadata.
pub(super) fn when(snapshot: &SnapshotSummary) -> String {
    local_time(snapshot).map_or_else(
        || short_id(&snapshot.id).to_string(),
        |at| at.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

pub(super) fn short_id(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// A snapshot in a sentence: its label in quotes, otherwise its kind and
/// time, as in "Quicksave · 2026-12-08 14:21:07".
pub(super) fn snapshot_name(snapshot: &SnapshotSummary) -> String {
    match &snapshot.label {
        Some(label) => format!("“{label}”"),
        None => format!("{} · {}", kind_title(snapshot), when(snapshot)),
    }
}

/// A compact name for toasts: the label in quotes, otherwise kind and short
/// local time (e.g. `Quicksave · 14:32` today, `Quicksave · yesterday 14:32`).
pub(super) fn short_snapshot_name(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    if let Some(label) = trimmed(snapshot.label.as_deref()) {
        return format!("\"{label}\"");
    }
    kind_and_time(snapshot, today)
}

/// Kind and short local time, as in `Quicksave · 14:32`.
pub(super) fn kind_and_time(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    let time = short_time(snapshot, today, "");
    format!("{} · {time}", kind_title(snapshot))
}

/// Local time without seconds, dated unless it's from today or yesterday.
/// `today_prefix` goes before a time from today.
pub(super) fn short_time(
    snapshot: &SnapshotSummary,
    today: NaiveDate,
    today_prefix: &str,
) -> String {
    let Some(at) = local_time(snapshot) else {
        return short_id(&snapshot.id).to_string();
    };
    let date = at.date_naive();
    if date == today {
        format!("{today_prefix}{}", at.format("%H:%M"))
    } else if Some(date) == today.pred_opt() {
        format!("yesterday {}", at.format("%H:%M"))
    } else {
        at.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn local_time(snapshot: &SnapshotSummary) -> Option<DateTime<Local>> {
    let at = DateTime::parse_from_rfc3339(snapshot.created_at.as_deref()?).ok()?;
    Some(at.with_timezone(&Local))
}

/// `text` without surrounding whitespace, or `None` when nothing is left.
pub(super) fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// A snapshot's kind as a title, for snapshots without a label:
/// "Quicksave", "Manual snapshot".
pub(super) fn kind_title(snapshot: &SnapshotSummary) -> &'static str {
    match snapshot.kind {
        Some(SnapshotKind::Manual) => "Manual snapshot",
        Some(SnapshotKind::Quick) => "Quicksave",
        Some(SnapshotKind::Auto) => "Auto-backup",
        Some(SnapshotKind::Safety) => "Safety snapshot",
        None => "Incomplete snapshot",
    }
}

pub(super) fn kind_name(snapshot: &SnapshotSummary) -> &'static str {
    match snapshot.kind {
        Some(SnapshotKind::Manual) => "manual",
        Some(SnapshotKind::Quick) => "quick",
        Some(SnapshotKind::Auto) => "auto",
        Some(SnapshotKind::Safety) => "safety",
        None => "incomplete",
    }
}

/// `count` of `noun`, as in "1 snapshot" or "3 snapshots".
pub(super) fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use savecore::types::SnapshotIntegrity;

    #[test]
    fn short_ids_drop_the_game() {
        assert_eq!(short_id("ds3/20000101T000000.000Z"), "20000101T000000.000Z");
        assert_eq!(short_id("/elsewhere/snap"), "snap");
    }

    #[test]
    fn short_snapshot_name_uses_label_or_kind_and_short_time() {
        let local = Local
            .with_ymd_and_hms(2026, 12, 13, 14, 32, 0)
            .single()
            .unwrap();
        let today = local.date_naive();
        let base = SnapshotSummary {
            id: "er/20261213T143200.000Z".into(),
            dir: String::new(),
            game_slug: "er".into(),
            created_at: Some(local.to_rfc3339()),
            kind: Some(SnapshotKind::Quick),
            label: None,
            folder: None,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
            attempts: 0,
            location: None,
        };
        assert_eq!(short_snapshot_name(&base, today), "Quicksave · 14:32");
        assert_eq!(
            short_snapshot_name(&base, today.succ_opt().unwrap()),
            "Quicksave · yesterday 14:32"
        );
        let labelled = SnapshotSummary {
            label: Some("Margit, fog gate".into()),
            ..base
        };
        assert_eq!(
            short_snapshot_name(&labelled, today),
            "\"Margit, fog gate\""
        );
    }
}
