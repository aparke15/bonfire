//! Shared by the tests.

use eframe::egui;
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

/// Draws one frame of `add` in a window of `size` that gets `events`.
pub(crate) fn frame(
    ctx: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
    add: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, add);
    output.textures_delta.clear();
    output
}

/// Pressing `key` without modifiers.
pub(crate) fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}
