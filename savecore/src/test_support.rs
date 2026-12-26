//! Shared fixtures for tests, here and (with the `test-support` feature) in
//! other crates. Everything lives in a temporary directory that is removed
//! on drop; nothing reads the real config, env vars, home directory,
//! registry or Steam.

use crate::{
    GameIds, GameManifest, SaveLocations, api,
    clock::Clock,
    config::{Environment, Os, SettingsOverrides},
    context::Context,
    process::{ProcessInfo, ProcessProvider},
    snapshot::{FORMAT_VERSION, METADATA_FILE, SnapshotKind, SnapshotMetadata},
    types::{BackupRequest, BackupResult, SnapshotFilter},
};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Duration, Utc};
use std::{
    fs,
    io::Write,
    ops::Deref,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub const STEAM_ID: &str = "76561198000000000";
/// [`STEAM_ID`] as Dark Souls III spells its save folder (hex SteamID64).
pub const STEAM_ID_HEX: &str = "01100001025e4c00";
/// [`STEAM_ID`] as Dark Souls Remastered spells its save folder (the 32-bit
/// account ID).
const STEAM_ACCOUNT_ID: &str = "39734272";
const DS3_PROTON_SAVE_SUBDIR: &str =
    "compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII";
const DS3_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"374320\"\n  \"name\" \"DARK SOULS III\"\n  \"installdir\" \"DARK SOULS III\"\n}\n";

const ER_PROTON_SAVE_SUBDIR: &str =
    "compatdata/1245620/pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing";
const ER_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"1245620\"\n  \"name\" \"ELDEN RING\"\n  \"installdir\" \"ELDEN RING\"\n}\n";

const DS2_PROTON_SAVE_SUBDIR: &str =
    "compatdata/236430/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsII";
const DS2_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"236430\"\n  \"name\" \"Dark Souls II\"\n  \"installdir\" \"Dark Souls II\"\n}\n";
const DS2_SOTFS_PROTON_SAVE_SUBDIR: &str =
    "compatdata/335300/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsII";
const DS2_SOTFS_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"335300\"\n  \"name\" \"Dark Souls II: Scholar of the First Sin\"\n  \"installdir\" \"Dark Souls II Scholar of the First Sin\"\n}\n";

const DS1R_PROTON_SAVE_SUBDIR: &str =
    "compatdata/570940/pfx/drive_c/users/steamuser/Documents/NBGI/DARK SOULS REMASTERED";
const DS1R_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"570940\"\n  \"name\" \"DARK SOULS REMASTERED\"\n  \"installdir\" \"DARK SOULS REMASTERED\"\n}\n";

const SEKIRO_PROTON_SAVE_SUBDIR: &str =
    "compatdata/814380/pfx/drive_c/users/steamuser/AppData/Roaming/Sekiro";
const SEKIRO_APP_MANIFEST: &str = "\"AppState\"\n{\n  \"appid\" \"814380\"\n  \"name\" \"Sekiro\"\n  \"installdir\" \"Sekiro\"\n}\n";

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

/// A process table that counts how often it is read. Clones share the
/// count.
#[derive(Clone, Default)]
pub struct CountedProcesses {
    processes: Vec<ProcessInfo>,
    reads: Arc<AtomicUsize>,
}

impl CountedProcesses {
    pub fn running(exe: &str) -> Self {
        Self {
            processes: vec![process_named(exe)],
            ..Self::default()
        }
    }

    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl ProcessProvider for CountedProcesses {
    fn running_processes(&self) -> anyhow::Result<Vec<ProcessInfo>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.processes.clone())
    }
}

/// A running process with the executable `exe`.
pub fn process_named(exe: &str) -> ProcessInfo {
    ProcessInfo {
        pid: 4242,
        exe_name: Some(exe.into()),
        ..Default::default()
    }
}

/// A fake host with a Steam install holding Dark Souls III, one save file
/// and a backup root, all inside a temporary directory. The save is laid out
/// the way the host OS keeps it: under the fake `%APPDATA%` on Windows,
/// inside the Proton prefix on Linux.
pub struct Fixture {
    pub dir: TestDir,
    pub steam_root: Utf8PathBuf,
    pub save_dir: Utf8PathBuf,
    pub backup_root: Utf8PathBuf,
    /// The clock of every context the fixture builds.
    pub clock: TestClock,
}

impl Fixture {
    pub fn ds3() -> Self {
        Self::ds3_in_library(None)
    }

    /// DS3 installed in a second library listed in `libraryfolders.vdf`.
    pub fn ds3_in_secondary_library() -> Self {
        Self::ds3_in_library(Some("library2"))
    }

    fn ds3_in_library(secondary: Option<&str>) -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        fs::create_dir_all(steam_root.join("steamapps")).unwrap();
        let library = match secondary {
            Some(name) => {
                let library = dir.join(name);
                fs::write(
                    steam_root.join("steamapps/libraryfolders.vdf"),
                    format!(
                        "\"libraryfolders\"\n{{\n  \"1\"\n  {{\n    \"path\" \"{library}\"\n  }}\n}}\n"
                    ),
                )
                .unwrap();
                library
            }
            None => {
                fs::write(
                    steam_root.join("steamapps/libraryfolders.vdf"),
                    "\"libraryfolders\"\n{\n}\n",
                )
                .unwrap();
                steam_root.clone()
            }
        };
        let steamapps = library.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        fs::write(steamapps.join("appmanifest_374320.acf"), DS3_APP_MANIFEST).unwrap();
        let save_parent = match Os::host() {
            Os::Windows => app_data(&dir).join("DarkSoulsIII"),
            Os::Linux => steamapps.join(DS3_PROTON_SAVE_SUBDIR),
        };
        let save_dir = save_parent.join(STEAM_ID_HEX);
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("DS30000.sl2"), b"fake save").unwrap();
        let backup_root = dir.join("data/backups");
        Self {
            dir,
            steam_root,
            save_dir,
            backup_root,
            clock: test_clock(),
        }
    }

    /// Elden Ring installed, with `save` as the live `ER0000.sl2` of
    /// [`STEAM_ID`].
    pub fn elden_ring(save: &[u8]) -> Self {
        Self::installed(
            ("AppData/Roaming/EldenRing", ER_PROTON_SAVE_SUBDIR, STEAM_ID),
            ("appmanifest_1245620.acf", ER_APP_MANIFEST),
            ("ER0000.sl2", save),
        )
    }

    /// Sekiro installed, with `save` as the live `S0000.sl2` of
    /// [`STEAM_ID`].
    pub fn sekiro(save: &[u8]) -> Self {
        Self::installed(
            (
                "AppData/Roaming/Sekiro",
                SEKIRO_PROTON_SAVE_SUBDIR,
                STEAM_ID,
            ),
            ("appmanifest_814380.acf", SEKIRO_APP_MANIFEST),
            ("S0000.sl2", save),
        )
    }

    /// Dark Souls Remastered installed, with `save` as the live
    /// `DRAKS0005.sl2` of [`STEAM_ID`].
    pub fn ds1r(save: &[u8]) -> Self {
        Self::installed(
            (
                "Documents/NBGI/DARK SOULS REMASTERED",
                DS1R_PROTON_SAVE_SUBDIR,
                STEAM_ACCOUNT_ID,
            ),
            ("appmanifest_570940.acf", DS1R_APP_MANIFEST),
            ("DRAKS0005.sl2", save),
        )
    }

    /// Dark Souls II's original release installed, with `save` as the live
    /// `DARKSII0000.sl2` of [`STEAM_ID`].
    pub fn ds2(save: &[u8]) -> Self {
        Self::installed(
            (
                "AppData/Roaming/DarkSoulsII",
                DS2_PROTON_SAVE_SUBDIR,
                STEAM_ID_HEX,
            ),
            ("appmanifest_236430.acf", DS2_APP_MANIFEST),
            ("DARKSII0000.sl2", save),
        )
    }

    /// Dark Souls II: Scholar of the First Sin installed, with `save` as the
    /// live `DS2SOFS0000.sl2` of [`STEAM_ID`].
    pub fn ds2_sotfs(save: &[u8]) -> Self {
        Self::installed(
            (
                "AppData/Roaming/DarkSoulsII",
                DS2_SOTFS_PROTON_SAVE_SUBDIR,
                STEAM_ID_HEX,
            ),
            ("appmanifest_335300.acf", DS2_SOTFS_APP_MANIFEST),
            ("DS2SOFS0000.sl2", save),
        )
    }

    /// A game installed in the main Steam library, with its save folder
    /// (under the home folder on Windows, or the Proton subdirectory) for
    /// [`STEAM_ID`], named `account_dir`, holding one save file.
    fn installed(
        (home_subdir, proton_subdir, account_dir): (&str, &str, &str),
        (app_manifest_name, app_manifest): (&str, &str),
        (save_name, save): (&str, &[u8]),
    ) -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        let steamapps = steam_root.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        let save_parent = match Os::host() {
            Os::Windows => home(&dir).join(home_subdir),
            Os::Linux => steamapps.join(proton_subdir),
        };
        let save_dir = save_parent.join(account_dir);
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n}\n",
        )
        .unwrap();
        fs::write(steamapps.join(app_manifest_name), app_manifest).unwrap();
        fs::write(save_dir.join(save_name), save).unwrap();
        let backup_root = dir.join("data/backups");
        Self {
            dir,
            steam_root,
            save_dir,
            backup_root,
            clock: test_clock(),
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

    /// A fake host shaped like the real one (same [`Os`]), whose home
    /// directory, `%APPDATA%`, Documents and Steam roots all point into the
    /// fixture's temporary directory.
    pub fn environment(&self) -> Environment {
        let home = home(&self.dir);
        Environment {
            config_dir: Some(self.dir.join("config")),
            data_dir: Some(self.dir.join("data")),
            steam_root: None,
            current_dir: Some(self.dir.join("cwd")),
            os: Os::host(),
            vars: [
                ("HOME", home.clone()),
                ("USERPROFILE", home.clone()),
                ("APPDATA", app_data(&self.dir)),
                ("LOCALAPPDATA", home.join("AppData/Local")),
            ]
            .into_iter()
            .map(|(name, path)| (name.to_string(), path.into_string()))
            .collect(),
            documents_dir: Some(home.join("Documents")),
            home_dir: Some(home),
            steam_roots: vec![self.steam_root.clone()],
        }
    }

    pub fn ctx(&self) -> Context {
        self.ctx_with(FakeProcesses(Vec::new()))
    }

    pub fn ctx_running(&self, exe: &str) -> Context {
        self.ctx_with(FakeProcesses(vec![process_named(exe)]))
    }

    /// A manual snapshot of `game`'s live save.
    pub fn backup(&self, game: &str) -> BackupResult {
        let request = BackupRequest {
            game_slug: game.into(),
            ..Default::default()
        };
        crate::api::backup_game(&self.ctx(), &request).unwrap()
    }

    /// A context for the fixture that sees `processes` as the process table
    /// (say, [`SharedProcesses`] the test changes).
    pub fn ctx_with(&self, processes: impl ProcessProvider + 'static) -> Context {
        Context::load_with(SettingsOverrides::default(), &self.environment())
            .unwrap()
            .with_process_provider(processes)
            .with_clock(self.clock.clone())
            .with_stable_read(crate::stable::FAST)
    }

    /// The kinds of the Dark Souls III snapshots, newest first.
    pub fn kinds(&self) -> Vec<SnapshotKind> {
        api::list_snapshots(&self.ctx(), Some("ds3"), &SnapshotFilter::All)
            .unwrap()
            .snapshots
            .iter()
            .map(|snapshot| snapshot.kind.unwrap())
            .collect()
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

/// A clock that stands still until moved forward. Clones share the time,
/// so a test can keep one and advance the clock of every context built
/// with another.
#[derive(Debug, Clone)]
pub struct TestClock(Arc<Mutex<DateTime<Utc>>>);

impl TestClock {
    pub fn at(now: DateTime<Utc>) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// A [`TestClock`] at a fixed start time.
pub fn test_clock() -> TestClock {
    TestClock::at(
        DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
            .unwrap()
            .to_utc(),
    )
}

/// The fake home directory of a fixture in `dir`.
fn home(dir: &Utf8Path) -> Utf8PathBuf {
    dir.join("home")
}

/// The fake `%APPDATA%` of a fixture in `dir`.
fn app_data(dir: &Utf8Path) -> Utf8PathBuf {
    home(dir).join("AppData/Roaming")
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
        locations: None,
    }
}

/// The metadata of a manual snapshot of `game`, with nothing optional set.
pub fn metadata(game: &str) -> SnapshotMetadata {
    SnapshotMetadata {
        format_version: FORMAT_VERSION,
        game_slug: game.into(),
        game_name: game.into(),
        created_at: "2000-01-01T00:00:00.000Z".into(),
        kind: SnapshotKind::Manual,
        label: None,
        notes: None,
        folder: None,
        location: None,
        location_source: None,
        attempts: 0,
        steam_id64: None,
        source_path: "/saves".into(),
        files: Vec::new(),
        play_times: Default::default(),
        archive_sha256: String::new(),
        app_version: "test".into(),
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
