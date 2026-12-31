//! Runs the whole app on a made-up PC: a Steam install with Dark Souls III,
//! one save file, and config, data and backup folders of its own, all in a
//! temporary folder that is deleted on exit. Nothing of an installed Bonfire
//! is read or written, and both can run at once. For trying the tray,
//! hotkeys and overlay by hand:
//!
//! `cargo run -p saveui --example sandbox -- [config.toml] [--minimized]`
//!
//! `config.toml` is copied in as the sandbox's settings. Give it hotkeys an
//! installed copy doesn't hold, and `active_game = "ds3"` under `[app]`: no
//! game runs, so that is what the hotkeys act on. The quick slot starts with
//! a quicksave labelled "Vordt". A quitout fails, there being no game.

use savecore::{api, test_support::Fixture, types::QuickRequest};

fn main() -> anyhow::Result<()> {
    let fixture = Fixture::ds3();
    let config = std::env::args().skip(1).find(|arg| !arg.starts_with("--"));
    if let Some(config) = config {
        fixture.write_config(&std::fs::read_to_string(config)?);
    }
    let saved = api::quicksave(&fixture.ctx(), &QuickRequest::new("ds3"))?;
    api::label_snapshot(&fixture.ctx(), saved.backup.display_id(), Some("Vordt"))?;
    println!("sandbox in {}", &*fixture.dir);
    saveui::run_in(move || fixture.environment())
}
