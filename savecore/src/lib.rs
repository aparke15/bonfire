use serde::{Deserialize, Serialize};

pub mod api;
pub mod archive;
pub mod atomic;
pub mod characters;
pub mod clock;
pub mod config;
pub mod context;
mod detect;
pub mod folders;
pub mod locations;
pub mod manifest;
pub mod memory;
pub mod process;
mod quick;
pub mod quitout;
pub mod resolve;
mod restore;
mod retention;
mod save_files;
pub mod snapshot;
pub mod stable;
pub mod steam;
mod store;
mod take;
mod trash;
pub mod types;
pub mod watch;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use config::{Environment, Os, Settings, SettingsOverrides};
pub use context::Context;
/// The `toml_edit` that [`config::ConfigDocument`] uses, for frontends that
/// edit their own tables of `config.toml`.
pub use toml_edit;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameManifest {
    pub name: String,
    pub slug: String,
    pub ids: Option<GameIds>,
    pub save_locations: SaveLocations,
    /// File-name globs for the game's save files. Only matching files are
    /// backed up and restored.
    pub patterns: Vec<String>,
    pub notes: Option<String>,
    /// The save format, when moving characters between saves is supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub characters: Option<CharacterFormat>,
    /// The save format, when Bonfire can read where the character being
    /// played is (see [`snapshot::SnapshotMetadata::location`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<LocationFormat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterFormat {
    /// [`characters::elden_ring`].
    EldenRing,
    /// Sekiro's `S0000.sl2`.
    Sekiro,
    /// Dark Souls Remastered's `DRAKS0005.sl2`.
    Ds1r,
    /// Dark Souls II's `DARKSII0000.sl2`.
    Ds2,
    /// Dark Souls II: Scholar of the First Sin's `DS2SOFS0000.sl2`.
    Ds2Sotfs,
    /// Dark Souls III's `DS30000.sl2` (and Seamless Co-op's `.co2`).
    Ds3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationFormat {
    /// [`characters::elden_ring`].
    EldenRing,
    /// Sekiro's `S0000.sl2`.
    Sekiro,
    /// Dark Souls Remastered's `DRAKS0005.sl2`.
    Ds1r,
    /// Dark Souls II's `DARKSII0000.sl2`.
    Ds2,
    /// Dark Souls II: Scholar of the First Sin's `DS2SOFS0000.sl2`.
    Ds2Sotfs,
    /// Dark Souls III's `DS30000.sl2`.
    Ds3,
}

impl GameManifest {
    pub fn steam_appid(&self) -> Option<u32> {
        self.ids.as_ref().and_then(|ids| ids.steam)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameIds {
    pub steam: Option<u32>,
    #[serde(default)]
    pub proc: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveLocations {
    pub windows: Vec<String>,
    pub linux: Vec<String>,
}

/// The built-in manifests, without the user's override file (see
/// [`manifest`]).
pub fn load_manifests() -> anyhow::Result<Vec<GameManifest>> {
    manifest::built_in()
}
