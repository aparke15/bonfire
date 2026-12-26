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

    fn ds3_in_library(library: Option<&str>) -> Self {
        Self::installed(
            library,
            (374320, "DARK SOULS III"),
            ("AppData/Roaming/DarkSoulsIII", STEAM_ID_HEX),
            ("DS30000.sl2", b"fake save"),
        )
    }

    /// Elden Ring installed, with `save` as the live `ER0000.sl2` of
    /// [`STEAM_ID`].
    pub fn elden_ring(save: &[u8]) -> Self {
        Self::installed(
            None,
            (1245620, "ELDEN RING"),
            ("AppData/Roaming/EldenRing", STEAM_ID),
            ("ER0000.sl2", save),
        )
    }

    /// Sekiro installed, with `save` as the live `S0000.sl2` of
    /// [`STEAM_ID`].
    pub fn sekiro(save: &[u8]) -> Self {
        Self::installed(
            None,
            (814380, "Sekiro"),
            ("AppData/Roaming/Sekiro", STEAM_ID),
            ("S0000.sl2", save),
        )
    }

    /// Dark Souls Remastered installed, with `save` as the live
    /// `DRAKS0005.sl2` of [`STEAM_ID`].
    pub fn ds1r(save: &[u8]) -> Self {
        Self::installed(
            None,
            (570940, "DARK SOULS REMASTERED"),
            ("Documents/NBGI/DARK SOULS REMASTERED", STEAM_ACCOUNT_ID),
            ("DRAKS0005.sl2", save),
        )
    }

    /// Dark Souls II's original release installed, with `save` as the live
    /// `DARKSII0000.sl2` of [`STEAM_ID`].
    pub fn ds2(save: &[u8]) -> Self {
        Self::installed(
            None,
            (236430, "Dark Souls II"),
            ("AppData/Roaming/DarkSoulsII", STEAM_ID_HEX),
            ("DARKSII0000.sl2", save),
        )
    }

    /// Dark Souls II: Scholar of the First Sin installed, with `save` as the
    /// live `DS2SOFS0000.sl2` of [`STEAM_ID`].
    pub fn ds2_sotfs(save: &[u8]) -> Self {
        Self::installed(
            None,
            (335300, "Dark Souls II Scholar of the First Sin"),
            ("AppData/Roaming/DarkSoulsII", STEAM_ID_HEX),
            ("DS2SOFS0000.sl2", save),
        )
    }

    /// A game installed in the main Steam library, or in a second one named
    /// `library`, with its save folder (`home_subdir` of the home folder on
    /// Windows, of the Proton user on Linux) for [`STEAM_ID`], named
    /// `account_dir`, holding one save file.
    fn installed(
        library: Option<&str>,
        (appid, name): (u32, &str),
        (home_subdir, account_dir): (&str, &str),
        (save_name, save): (&str, &[u8]),
    ) -> Self {
        let dir = temp_dir();
        let steam_root = dir.join("steam");
        fs::create_dir_all(steam_root.join("steamapps")).unwrap();
        let library = library.map(|name| dir.join(name));
        let entry = library.as_ref().map_or_else(String::new, |library| {
            format!("  \"1\"\n  {{\n    \"path\" \"{library}\"\n  }}\n")
        });
        fs::write(
            steam_root.join("steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n{entry}}}\n"),
        )
        .unwrap();
        let steamapps = library.as_ref().unwrap_or(&steam_root).join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        fs::write(
            steamapps.join(format!("appmanifest_{appid}.acf")),
            app_manifest(appid, name),
        )
        .unwrap();
        let home = match Os::host() {
            Os::Windows => home(&dir),
            Os::Linux => steamapps.join(format!("compatdata/{appid}/pfx/drive_c/users/steamuser")),
        };
        let save_dir = home.join(home_subdir).join(account_dir);
        fs::create_dir_all(&save_dir).unwrap();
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

/// The `appmanifest_<appid>.acf` Steam writes for an installed app.
pub fn app_manifest(appid: u32, name: &str) -> String {
    format!(
        "\"AppState\"\n{{\n  \"appid\" \"{appid}\"\n  \"name\" \"{name}\"\n  \"installdir\" \"{name}\"\n}}\n"
    )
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
