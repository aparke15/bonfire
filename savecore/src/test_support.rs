//! Shared fixtures for unit tests. Everything lives in a temporary directory
//! that is removed on drop; nothing reads the real config, env vars or Steam.

// `Fixture` is only used by the API tests, which don't run on Windows.
#![cfg_attr(windows, allow(dead_code, unused_imports))]

use crate::{
    GameIds, GameManifest, SaveLocations,
    config::{Environment, SettingsOverrides},
    context::Context,
    process::{ProcessInfo, ProcessProvider},
    snapshot::METADATA_FILE,
};
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    fs,
    io::Write,
    ops::Deref,
    sync::{Arc, Mutex},
};

pub const STEAM_ID: &str = "76561198000000000";
/// [`STEAM_ID`] as Dark Souls III spells its save folder (hex SteamID64).
pub const STEAM_ID_HEX: &str = "01100001025e4c00";
const DS3_SAVE_SUBDIR: &str =
    "compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII";
const DS3_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"374320\"\n  \"name\" \"DARK SOULS III\"\n  \"installdir\" \"DARK SOULS III\"\n}\n";

const ER_SAVE_SUBDIR: &str =
    "compatdata/1245620/pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing";
const ER_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"1245620\"\n  \"name\" \"ELDEN RING\"\n  \"installdir\" \"ELDEN RING\"\n}\n";

/// A temporary directory, deleted on drop.
pub struct TestDir {
    _dir: tempfile::TempDir,
    path: Utf8PathBuf,
}

impl Deref for TestDir {
    type Target = Utf8Path;
    fn deref(&self) -> &Utf8Path {
        &self.path
    }
}

pub fn temp_dir() -> TestDir {
    let dir = tempfile::Builder::new()
        .prefix("savecore-test-")
        .tempdir()
        .unwrap();
    let path = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
    TestDir { _dir: dir, path }
}

pub struct FakeProcesses(pub Vec<ProcessInfo>);

impl ProcessProvider for FakeProcesses {
    fn running_processes(&self) -> anyhow::Result<Vec<ProcessInfo>> {
        Ok(self.0.clone())
    }
}

/// A process table the test can change while something polls it.
#[derive(Clone, Default)]
pub struct SharedProcesses(Arc<Mutex<Vec<ProcessInfo>>>);

impl SharedProcesses {
    pub fn running(exe: &str) -> Self {
        let shared = Self::default();
        shared.set_running(exe);
        shared
    }

    pub fn set_running(&self, exe: &str) {
        self.set(vec![process_named(exe)]);
    }

    pub fn set(&self, processes: Vec<ProcessInfo>) {
        *self.0.lock().unwrap() = processes;
    }
}

impl ProcessProvider for SharedProcesses {
    fn running_processes(&self) -> anyhow::Result<Vec<ProcessInfo>> {
        Ok(self.0.lock().unwrap().clone())
    }
}

fn process_named(exe: &str) -> ProcessInfo {
    ProcessInfo {
        pid: 4242,
        exe_name: Some(exe.into()),
        ..Default::default()
    }
}

/// A fake Steam install with Dark Souls III and one save file, plus a backup
/// root, all inside a temporary directory.
pub struct Fixture {
    pub dir: TestDir,
    pub steam_root: Utf8PathBuf,
    pub save_dir: Utf8PathBuf,
    pub backup_root: Utf8PathBuf,
}

impl Fixture {
    pub fn ds3() -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        let steamapps = steam_root.join("steamapps");
        let save_dir = steamapps.join(DS3_SAVE_SUBDIR).join(STEAM_ID_HEX);
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n}\n",
        )
        .unwrap();
        fs::write(steamapps.join("appmanifest_374320.acf"), DS3_APP_MANIFEST).unwrap();
        fs::write(save_dir.join("DS30000.sl2"), b"fake save").unwrap();
        let backup_root = dir.join("data/backups");
        Self {
            dir,
            steam_root,
            save_dir,
            backup_root,
        }
    }

    /// DS3 installed in a second library listed in `libraryfolders.vdf`.
    pub fn ds3_in_secondary_library() -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        let secondary = dir.join("library2");
        fs::create_dir_all(steam_root.join("steamapps")).unwrap();
        fs::write(
            steam_root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n  \"1\"\n  {{\n    \"path\" \"{secondary}\"\n  }}\n}}\n"
            ),
        )
        .unwrap();
        let save_dir = secondary
            .join("steamapps")
            .join(DS3_SAVE_SUBDIR)
            .join(STEAM_ID_HEX);
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(
            secondary.join("steamapps/appmanifest_374320.acf"),
            DS3_APP_MANIFEST,
        )
        .unwrap();
        fs::write(save_dir.join("DS30000.sl2"), b"fake save").unwrap();
        let backup_root = dir.join("data/backups");
        Self {
            dir,
            steam_root,
            save_dir,
            backup_root,
        }
    }

    /// Elden Ring installed, with `save` as the live `ER0000.sl2` of
    /// [`STEAM_ID`].
    pub fn elden_ring(save: &[u8]) -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        let steamapps = steam_root.join("steamapps");
        let save_dir = steamapps.join(ER_SAVE_SUBDIR).join(STEAM_ID);
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n}\n",
        )
        .unwrap();
        fs::write(steamapps.join("appmanifest_1245620.acf"), ER_APP_MANIFEST).unwrap();
        fs::write(save_dir.join("ER0000.sl2"), save).unwrap();
        let backup_root = dir.join("data/backups");
        Self {
            dir,
            steam_root,
            save_dir,
            backup_root,
        }
    }

    pub fn save_file(&self) -> Utf8PathBuf {
        self.save_dir.join("DS30000.sl2")
    }

    /// Adds a second Steam account's save directory (`steam_id` is a
    /// decimal SteamID64); returns it.
    pub fn add_steam_account(&self, steam_id: &str, contents: &[u8]) -> Utf8PathBuf {
        let hex = format!("{:016x}", steam_id.parse::<u64>().unwrap());
        let dir = self.save_dir.with_file_name(hex);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("DS30001.sl2"), contents).unwrap();
        dir
    }

    pub fn env(&self) -> Environment {
        Environment {
            config_dir: Some(self.dir.join("config")),
            data_dir: Some(self.dir.join("data")),
            steam_root: Some(self.steam_root.to_string()),
            current_dir: Some(self.dir.join("cwd")),
        }
    }

    pub fn ctx(&self) -> Context {
        self.ctx_with(Vec::new())
    }

    pub fn ctx_running(&self, exe: &str) -> Context {
        self.ctx_with(vec![process_named(exe)])
    }

    fn ctx_with(&self, processes: Vec<ProcessInfo>) -> Context {
        Context::load_with(SettingsOverrides::default(), &self.env())
            .unwrap()
            .with_process_provider(FakeProcesses(processes))
            .with_stable_read(crate::stable::FAST)
    }

    /// Writes the config file the fixture's contexts load.
    pub fn write_config(&self, contents: &str) {
        let dir = self.dir.join("config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), contents).unwrap();
    }

    /// Updates a snapshot's recorded archive checksum after a test replaced
    /// its archive, so the test reaches checks past the integrity check.
    pub fn rewrite_archive_hash(&self, snapshot_dir: &Utf8Path) {
        let path = snapshot_dir.join(METADATA_FILE);
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        metadata["archive_sha256"] = crate::archive::sha256_file(&snapshot_dir.join("payload.zip"))
            .unwrap()
            .into();
        fs::write(path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    }
}

pub fn manifest(slug: &str) -> GameManifest {
    GameManifest {
        name: slug.to_string(),
        slug: slug.to_string(),
        ids: Some(GameIds {
            steam: None,
            proc: Vec::new(),
        }),
        save_locations: SaveLocations {
            windows: Vec::new(),
            linux: Vec::new(),
        },
        patterns: Vec::new(),
        notes: None,
        characters: None,
    }
}

/// Writes a zip without any of `archive`'s name validation, to simulate
/// archives made by other tools.
pub fn write_raw_zip(path: &Utf8Path, entries: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, contents) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap();
}
