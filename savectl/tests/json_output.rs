use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const STEAM_ID: &str = "76561198000000000";
const PROTON_DS3_SAVES: &str =
    "steam/steamapps/compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII";

#[test]
fn detect_json_outputs_typed_result() {
    let fixture = Fixture::new();
    let json = fixture.json(&["detect"]);

    assert_eq!(json["games"][0]["slug"], "ds3");
    assert!(json["games"][0]["save_candidates"].is_array());
}

#[test]
fn backup_dry_run_json_outputs_plan_without_writing() {
    let fixture = Fixture::new();
    let json = fixture.json(&["backup", "ds3", "--dry-run"]);

    assert_eq!(json["game_slug"], "ds3");
    assert_eq!(json["dry_run"], true);
    assert!(
        json["source_save_path"]
            .as_str()
            .unwrap()
            .ends_with(STEAM_ID)
    );
    assert_eq!(json["files"][0]["path"], "DS30000.sl2");
    assert!(json["metadata"].is_null());
    assert!(!fixture.backup_root().exists());
}

#[test]
fn backup_defaults_to_the_platform_data_dir() {
    let fixture = Fixture::new();
    let json = fixture.json(&["backup", "ds3", "--label", "before boss"]);

    let dir = PathBuf::from(json["snapshot_dir"].as_str().unwrap());
    assert!(dir.starts_with(fixture.backup_root()), "{}", dir.display());
    assert_eq!(json["metadata"]["label"], "before boss");
    assert_eq!(json["metadata"]["format_version"], 1);
    assert!(!fixture.root.path().join("work/backups").exists());
}

#[test]
fn backup_root_flag_overrides_default() {
    let fixture = Fixture::new();
    let json = fixture.json(&["--backup-root", "here", "backup", "ds3"]);

    let dir = PathBuf::from(json["snapshot_dir"].as_str().unwrap());
    assert!(
        dir.starts_with(fixture.root.path().join("work/here")),
        "{}",
        dir.display()
    );
}

#[test]
fn plan_restore_json_outputs_resolved_paths() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();
    let json = fixture.json(&["plan-restore", "ds3", &snapshot]);

    assert_eq!(json["target_game_slug"], "ds3");
    assert_eq!(json["snapshot"]["id"], snapshot.as_str());
    assert_eq!(json["snapshot"]["integrity"], "verified");
    assert!(
        json["restore_destination_path"]
            .as_str()
            .unwrap()
            .ends_with(STEAM_ID)
    );
    assert_eq!(json["files_to_restore"][0]["action"], "overwrite");
}

#[test]
fn restore_dry_run_json_outputs_typed_result() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();
    let json = fixture.json(&["restore", "ds3", &snapshot, "--dry-run"]);

    assert_eq!(json["dry_run"], true);
    assert_eq!(
        json["plan"]["files_to_restore"].as_array().unwrap().len(),
        1
    );
    assert!(json["safety_backup"].is_null());
}

#[test]
fn restore_writes_save_and_safety_backup() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();
    fs::write(fixture.save_file(), b"changed").unwrap();

    let json = fixture.json(&["restore", "ds3", &snapshot]);

    assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    assert_eq!(json["safety_backup"]["metadata"]["kind"], "safety");
}

#[test]
fn list_snapshots_json_outputs_catalog() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();
    let json = fixture.json(&["list-snapshots"]);

    assert_eq!(json["backup_root"], fixture.backup_root().to_str().unwrap());
    assert_eq!(json["snapshots"][0]["id"], snapshot.as_str());
    assert_eq!(json["snapshots"][0]["kind"], "manual");
}

#[test]
fn show_snapshot_json_outputs_metadata() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();
    let json = fixture.json(&["show-snapshot", &snapshot]);

    assert_eq!(json["snapshot"]["game_slug"], "ds3");
    assert_eq!(json["snapshot"]["integrity"], "verified");
    assert_eq!(json["metadata"]["files"][0]["path"], "DS30000.sl2");
}

#[test]
fn show_config_json_outputs_effective_settings() {
    let fixture = Fixture::new();
    let json = fixture.json(&["show-config"]);

    assert_eq!(json["config_loaded"], false);
    assert_eq!(json["backup_root"], fixture.backup_root().to_str().unwrap());
    assert_eq!(json["config_path"], fixture.config_path().to_str().unwrap());
}

#[test]
fn config_flag_is_honored() {
    let fixture = Fixture::new();
    let config = fixture.root.path().join("custom.toml");
    fs::write(&config, "[paths]\nbackup_root = \"custom-backups\"\n").unwrap();

    let json = fixture.json(&["--config", config.to_str().unwrap(), "show-config"]);

    assert_eq!(json["config_loaded"], true);
    assert_eq!(
        json["backup_root"],
        fixture.root.path().join("custom-backups").to_str().unwrap()
    );
}

#[test]
fn check_running_json_outputs_activity_result() {
    let fixture = Fixture::new();
    let json = fixture.json(&["check-running", "ds3"]);

    assert_eq!(json["games"][0]["game_slug"], "ds3");
    assert_eq!(json["games"][0]["process_hints"][0], "DarkSoulsIII.exe");
    assert!(json["games"][0]["running_processes"].is_array());
}

#[test]
fn json_errors_are_structured_on_stderr() {
    let fixture = Fixture::new();
    let output = fixture.run(&["backup", "unknown", "--dry-run", "--json"]);

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let json: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown game 'unknown'")
    );
}

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("savectl-test-")
            .tempdir()
            .unwrap();
        for dir in [
            "work",
            "home",
            "xdg-config",
            "xdg-data",
            "appdata",
            "localappdata",
        ] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let fixture = Self { root };
        write_fake_ds3_steam_root(&fixture.root.path().join("steam"));
        let save_dir = fixture.save_file().parent().unwrap().to_path_buf();
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(fixture.save_file(), b"fake save").unwrap();
        fixture
    }

    /// The default config path: `$XDG_CONFIG_HOME/soft-souls/config.toml`.
    fn config_path(&self) -> PathBuf {
        self.root.path().join("xdg-config/soft-souls/config.toml")
    }

    fn backup_root(&self) -> PathBuf {
        self.root.path().join("xdg-data/soft-souls/backups")
    }

    /// Where the DS3 manifest looks on this platform: the Proton prefix on
    /// Linux, `%APPDATA%` (pointed into the fixture by `run`) on Windows.
    fn save_file(&self) -> PathBuf {
        let saves = if cfg!(windows) {
            self.root.path().join("appdata/DarkSoulsIII")
        } else {
            self.root.path().join(PROTON_DS3_SAVES)
        };
        saves.join(STEAM_ID).join("DS30000.sl2")
    }

    fn run(&self, args: &[&str]) -> Output {
        let root = self.root.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_savectl"));
        // `directories` only follows XDG_* on Linux; Windows uses Known
        // Folders, which no environment variable redirects. Pin the config
        // file and backup root there so the tests never touch the real
        // profile. A test's own flags win; a test's `--config` also supplies
        // the backup root.
        if !cfg!(target_os = "linux") && !args.contains(&"--config") {
            command.arg("--config").arg(self.config_path());
            if !args.contains(&"--backup-root") {
                command.arg("--backup-root").arg(self.backup_root());
            }
        }
        command
            .args(args)
            .current_dir(root.join("work"))
            .env("soft_souls_steam_root", root.join("steam"))
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("HOME", root.join("home"))
            .env("APPDATA", root.join("appdata"))
            .env("LOCALAPPDATA", root.join("localappdata"))
            .env("USERPROFILE", root.join("home"))
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let output = self.run(&args);
        assert!(
            output.status.success(),
            "command failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn create_snapshot(&self) -> String {
        self.json(&["backup", "ds3"])["snapshot_id"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

fn write_fake_ds3_steam_root(root: &Path) {
    let steamapps = root.join("steamapps");
    fs::create_dir_all(&steamapps).unwrap();
    fs::write(
        steamapps.join("libraryfolders.vdf"),
        "\"libraryfolders\"\n{\n}\n",
    )
    .unwrap();
    fs::write(
        steamapps.join("appmanifest_374320.acf"),
        "\"AppState\"\n{\n  \"appid\" \"374320\"\n  \"name\" \"DARK SOULS III\"\n  \"installdir\" \"DARK SOULS III\"\n}\n",
    )
    .unwrap();
}
