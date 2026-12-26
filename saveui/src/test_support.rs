//! Shared by the tests.

use savecore::types::{SnapshotIntegrity, SnapshotSummary};

/// Snapshot `id`, with nothing else known about it.
pub(crate) fn snapshot(id: &str) -> SnapshotSummary {
    SnapshotSummary {
        id: id.into(),
        dir: String::new(),
        game_slug: id.split('/').next().unwrap_or(id).into(),
        created_at: None,
        kind: None,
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
