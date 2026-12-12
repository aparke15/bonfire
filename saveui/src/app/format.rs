//! How snapshots and times are written in the window.

use savecore::{snapshot::SnapshotKind, types::SnapshotSummary};

/// Creation time in local time, or the ID for snapshots without metadata.
pub(super) fn when(snapshot: &SnapshotSummary) -> String {
    snapshot
        .created_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| short_id(&snapshot.id).to_string())
}

/// An RFC 3339 time in local time, for display.
pub(super) fn local_time(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| at.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_ids_drop_the_game() {
        assert_eq!(short_id("ds3/20000101T000000.000Z"), "20000101T000000.000Z");
        assert_eq!(short_id("/elsewhere/snap"), "snap");
    }
}
