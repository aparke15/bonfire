use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Dark Souls III names account folders with the SteamID64 in hex
/// (76561198000000000 here).
const STEAM_ID_DIR: &str = "01100001025e4c00";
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
            .ends_with(STEAM_ID_DIR)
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
            .ends_with(STEAM_ID_DIR)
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
    assert_eq!(json["manifests_loaded"], false);
    assert_eq!(
        json["manifests_path"],
        fixture
            .config_path()
            .with_file_name("games.json")
            .to_str()
            .unwrap()
    );
}

#[test]
fn manifest_override_next_to_the_config_adds_games() {
    let fixture = Fixture::new();
    let config_dir = fixture.root.path().join("xdg-config/soft-souls");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("games.json"),
        r#"[{ "name": "Custom", "slug": "custom", "ids": null,
              "save_locations": { "windows": ["%AppData%/Custom"], "linux": ["~/custom"] },
              "patterns": ["*.sav"], "notes": null }]"#,
    )
    .unwrap();

    assert_eq!(fixture.json(&["show-config"])["manifests_loaded"], true);
    let output = fixture.run(&["check-running", "custom", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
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
fn quicksave_and_quickload_round_trip() {
    let fixture = Fixture::new();
    let first = fixture.json(&["quicksave", "ds3"]);
    let first_id = first["backup"]["snapshot_id"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["metadata"]["kind"], "quick");
    fs::write(fixture.save_file(), b"second").unwrap();
    let second = fixture.json(&["quicksave", "ds3"]);
    fs::write(fixture.save_file(), b"died").unwrap();

    let slots = fixture.json(&["quick", "ds3"]);
    assert_eq!(slots["current"], second["backup"]["snapshot_id"]);
    assert_eq!(slots["quicksaves"].as_array().unwrap().len(), 2);

    let slots = fixture.json(&["quick", "ds3", "--older"]);
    assert_eq!(slots["current"], first_id.as_str());

    let loaded = fixture.json(&["quickload", "ds3"]);
    assert_eq!(loaded["snapshot_id"], first_id.as_str());
    assert_eq!(loaded["attempts"], 1);
    assert_eq!(loaded["restore"]["plan"]["snapshot"]["attempts"], 1);
    assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    assert_eq!(
        loaded["restore"]["safety_backup"]["metadata"]["kind"],
        "safety"
    );

    let text = fixture.stdout(&["quickload", "ds3"]);
    assert!(text.contains("attempt 2"), "{text}");

    let shown = fixture.json(&["show-snapshot", &first_id]);
    assert_eq!(shown["snapshot"]["attempts"], 2);
    assert_eq!(shown["metadata"]["attempts"], 2);
    let shown_text = fixture.stdout(&["show-snapshot", &first_id]);
    assert!(shown_text.contains("attempts: 2"), "{shown_text}");

    let list_text = fixture.stdout(&["list-snapshots", "ds3"]);
    assert!(list_text.contains("(2 attempts)"), "{list_text}");
}

#[test]
fn quick_reports_a_corrupt_quick_slot_alongside_the_quicksaves() {
    let fixture = Fixture::new();
    let saved = fixture.json(&["quicksave", "ds3"]);
    let id = saved["backup"]["snapshot_id"].as_str().unwrap();
    fs::write(fixture.backup_root().join("ds3/quick.json"), b"{").unwrap();

    let slots = fixture.json(&["quick", "ds3"]);
    assert!(slots["current"].is_null());
    assert!(slots["problem"].as_str().unwrap().contains("quick.json"));
    assert_eq!(slots["quicksaves"][0]["id"], id);

    let output = fixture.stdout(&["quick", "ds3"]);
    assert!(output.contains("quick.json is unreadable"));
    assert!(output.contains("select a snapshot"));
    assert!(output.contains(id));
    assert!(!output.contains("no quicksaves"));
}

#[test]
fn quickload_without_steam_id64_uses_the_configured_account() {
    let fixture = Fixture::new();
    // A second account (76561198000000001, hex 01100001025e4c01) with its
    // own save, chosen in `[steam_ids]`.
    let other_dir = fixture
        .save_file()
        .parent()
        .unwrap()
        .with_file_name("01100001025e4c01");
    fs::create_dir_all(&other_dir).unwrap();
    fs::write(other_dir.join("DS30000.sl2"), b"second account").unwrap();
    fs::create_dir_all(fixture.config_path().parent().unwrap()).unwrap();
    fs::write(
        fixture.config_path(),
        "[steam_ids]\nds3 = \"76561198000000001\"\n",
    )
    .unwrap();

    let saved = fixture.json(&["quicksave", "ds3", "--steam-id64", "76561198000000000"]);
    assert_eq!(
        saved["backup"]["metadata"]["steam_id64"],
        "76561198000000000"
    );
    fs::write(other_dir.join("DS30000.sl2"), b"died").unwrap();

    let loaded = fixture.json(&["quickload", "ds3"]);
    assert!(
        loaded["restore"]["plan"]["restore_destination_path"]
            .as_str()
            .unwrap()
            .ends_with("01100001025e4c01")
    );
    assert_eq!(
        fs::read(other_dir.join("DS30000.sl2")).unwrap(),
        b"fake save"
    );
    assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
}

#[test]
fn quick_selection_flags_are_exclusive() {
    let fixture = Fixture::new();
    let output = fixture.run(&["quick", "ds3", "--older", "--newer"]);
    assert!(!output.status.success());
}

#[test]
fn label_sets_and_clears() {
    let fixture = Fixture::new();
    let snapshot = fixture.create_snapshot();

    let json = fixture.json(&["label", &snapshot, "Margit, full flasks"]);
    assert_eq!(json["label"], "Margit, full flasks");
    let shown = fixture.json(&["show-snapshot", &snapshot]);
    assert_eq!(shown["metadata"]["label"], "Margit, full flasks");
    assert_eq!(shown["snapshot"]["integrity"], "verified");

    let json = fixture.json(&["label", &snapshot]);
    assert!(json["label"].is_null());
}

#[test]
fn prune_applies_configured_retention() {
    let fixture = Fixture::new();
    let config_dir = fixture.root.path().join("xdg-config/soft-souls");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("config.toml"), "[retention]\nquick = 0\n").unwrap();
    let manual = fixture.create_snapshot();
    for contents in ["a", "b", "c"] {
        fs::write(fixture.save_file(), contents).unwrap();
        fixture.json(&["quicksave", "ds3"]);
    }
    fs::write(config_dir.join("config.toml"), "[retention]\nquick = 2\n").unwrap();

    let dry = fixture.json(&["prune", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["retention"]["quick"], 2);
    assert_eq!(dry["removed"].as_array().unwrap().len(), 1);
    assert_eq!(
        fixture.json(&["list-snapshots"])["snapshots"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let pruned = fixture.json(&["prune", "ds3"]);
    assert_eq!(pruned["removed"][0]["kind"], "quick");
    let left = fixture.json(&["list-snapshots"]);
    let ids = left["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|snapshot| snapshot["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 3);
    assert!(ids.contains(&manual.as_str()));
}

#[cfg(unix)]
#[test]
fn watch_reports_events_and_stops_on_ctrl_c() {
    use std::io::{BufRead, BufReader};

    let fixture = Fixture::new();
    let mut child = fixture
        .command(&["watch", "ds3", "--json", "--debounce", "0.1"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next_event =
        || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };

    assert_eq!(next_event()["event"], "watching");
    let started = next_event();
    assert_eq!(started["event"], "backup");
    assert_eq!(started["trigger"], "started");
    assert_eq!(started["result"]["snapshot"]["metadata"]["kind"], "auto");

    fs::write(fixture.save_file(), b"progress").unwrap();
    assert_eq!(next_event()["event"], "save_changed");
    let changed = next_event();
    assert_eq!(changed["trigger"], "save_changed");
    assert!(changed["result"]["snapshot"].is_object());

    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(next_event()["event"], "stopped");
    assert!(child.wait().unwrap().success());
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

#[test]
fn folders_delete_and_trash_round_trip() {
    let fixture = Fixture::new();
    let backup = fixture.json(&["backup", "ds3", "--folder", "Bosses"]);
    let id = backup["snapshot_id"].as_str().unwrap().to_string();
    assert_eq!(backup["metadata"]["folder"], "Bosses");

    let folders = fixture.json(&["folder", "list", "ds3"]);
    assert_eq!(folders["folders"][0]["name"], "Bosses");
    assert_eq!(folders["folders"][0]["snapshot_count"], 1);

    let listed = fixture.json(&["list-snapshots", "ds3", "--folder", "bosses"]);
    assert_eq!(listed["snapshots"].as_array().unwrap().len(), 1);
    let unfiled = fixture.json(&["list-snapshots", "ds3", "--unfiled"]);
    assert!(unfiled["snapshots"].as_array().unwrap().is_empty());

    let moved = fixture.json(&["move", &id]);
    assert!(moved["folder"].is_null());

    fixture.json(&["delete", &id]);
    assert!(
        fixture.json(&["list-snapshots"])["snapshots"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let trash = fixture.json(&["trash", "list"]);
    assert_eq!(trash["entries"][0]["summary"]["id"], id.as_str());

    // Without --yes nothing is deleted.
    let dry = fixture.json(&["trash", "empty"]);
    assert_eq!(dry["would_delete"][0], id.as_str());
    fixture.json(&["trash", "restore", &id]);
    assert_eq!(
        fixture.json(&["list-snapshots"])["snapshots"][0]["id"],
        id.as_str()
    );

    fixture.json(&["delete", &id]);
    let emptied = fixture.json(&["trash", "empty", "ds3", "--yes"]);
    assert_eq!(emptied["deleted"][0], id.as_str());
    assert!(
        fixture.json(&["trash", "list"])["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

// The next tests pin the exact bytes of output whose shape the CLI owns
// (not a serialized api type), so moving the rules behind the api can't
// change it.

#[test]
fn trash_empty_json_is_byte_for_byte_stable() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.stdout(&["trash", "empty", "--json"]),
        "{\n  \"dry_run\": true,\n  \"would_delete\": []\n}\n"
    );
    let first = fixture.create_snapshot();
    fs::write(fixture.save_file(), b"second").unwrap();
    let second = fixture.create_snapshot();
    fixture.json(&["delete", &first]);
    fixture.json(&["delete", &second]);

    // Newest trashed first, as `trash list` orders them.
    assert_eq!(
        fixture.stdout(&["trash", "empty", "--json"]),
        format!(
            "{{\n  \"dry_run\": true,\n  \"would_delete\": [\n    \"{second}\",\n    \"{first}\"\n  ]\n}}\n"
        )
    );
    assert_eq!(
        fixture.stdout(&["trash", "empty", "ds3", "--id", &first, "--json"]),
        format!("{{\n  \"dry_run\": true,\n  \"would_delete\": [\n    \"{first}\"\n  ]\n}}\n")
    );
    assert_eq!(
        fixture.json(&["trash", "list"])["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    assert_eq!(
        fixture.stdout(&["trash", "empty", "--id", &first, "--yes", "--json"]),
        format!("{{\n  \"deleted\": [\n    \"{first}\"\n  ],\n  \"dry_run\": false\n}}\n")
    );
    assert_eq!(
        fixture.stdout(&["trash", "empty", "ds3", "--yes", "--json"]),
        format!("{{\n  \"deleted\": [\n    \"{second}\"\n  ],\n  \"dry_run\": false\n}}\n")
    );
    assert_eq!(
        fixture.stdout(&["trash", "empty", "--yes", "--json"]),
        "{\n  \"deleted\": [],\n  \"dry_run\": false\n}\n"
    );
}

#[test]
fn folder_commands_json_is_byte_for_byte_stable() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.stdout(&["folder", "create", "ds3", " Bosses ", "--json"]),
        "{\n  \"folder\": \"Bosses\"\n}\n"
    );
    // Creating an existing folder in another letter case finds it.
    assert_eq!(
        fixture.stdout(&["folder", "create", "ds3", "BOSSES", "--json"]),
        "{\n  \"folder\": \"Bosses\"\n}\n"
    );
    fixture.json(&["backup", "ds3", "--folder", "bosses"]);
    fixture.json(&["backup", "ds3", "--folder", "Bosses"]);
    assert_eq!(
        fixture.stdout(&["folder", "rename", "ds3", "bosses", "Any%", "--json"]),
        "{\n  \"folder\": \"Any%\"\n}\n"
    );
    assert_eq!(
        fixture.stdout(&["folder", "remove", "ds3", "any%", "--json"]),
        "{\n  \"unfiled\": 2\n}\n"
    );
    assert_eq!(
        fixture.json(&["list-snapshots", "ds3", "--unfiled"])["snapshots"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn list_snapshots_folder_filter_ignores_case_and_spaces() {
    let fixture = Fixture::new();
    let filed = fixture.json(&["backup", "ds3", "--folder", "Any%"])["snapshot_id"]
        .as_str()
        .unwrap()
        .to_string();
    fs::write(fixture.save_file(), b"second").unwrap();
    let unfiled = fixture.create_snapshot();

    let ids = |args: &[&str]| {
        fixture.json(args)["snapshots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|snapshot| snapshot["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&["list-snapshots", "--folder", " ANY% "]),
        std::slice::from_ref(&filed)
    );
    assert_eq!(
        ids(&["list-snapshots", "ds3", "--unfiled"]),
        std::slice::from_ref(&unfiled)
    );
    assert_eq!(
        ids(&["list-snapshots", "--folder", "missing"]),
        Vec::<String>::new()
    );
    assert_eq!(ids(&["list-snapshots"]), [unfiled, filed]);
}

#[test]
fn locations_cli_round_trip_json_and_human_output() {
    let fixture = Fixture::new();
    let first = fixture.json(&[
        "backup",
        "ds3",
        "--folder",
        "Bosses",
        "--location",
        "  Altus Plateau  ",
    ])["snapshot_id"]
        .as_str()
        .unwrap()
        .to_string();
    fs::write(fixture.save_file(), b"second").unwrap();
    let second = fixture.create_snapshot();
    fs::write(fixture.save_file(), b"third").unwrap();
    let third = fixture.create_snapshot();

    // Multi-set with case variant.
    let set = fixture.json(&["location", "set", "  altus plateau ", &second, &third]);
    assert_eq!(set["location"], "altus plateau");
    assert_eq!(set["snapshots"].as_array().unwrap().len(), 2);

    // Move third to trash; live listing groups case-insensitively and keeps first spelling.
    fixture.json(&["delete", &third]);
    let listed = fixture.json(&["location", "list", "ds3"]);
    assert_eq!(listed["game_slug"], "ds3");
    assert_eq!(listed["locations"][0]["name"], "Altus Plateau");
    assert_eq!(listed["locations"][0]["snapshot_count"], 2);

    // list-snapshots --location cuts across folders (first is in Bosses, second is unfiled).
    let filtered = fixture.json(&["list-snapshots", "ds3", "--location", "ALTUS PLATEAU"]);
    assert_eq!(filtered["snapshots"].as_array().unwrap().len(), 2);

    // Human-readable list-snapshots and show-snapshot display the location.
    let human_list = fixture.stdout(&["list-snapshots", "ds3"]);
    assert!(human_list.contains("@ Altus Plateau"), "{human_list}");
    let human_show = fixture.stdout(&["show-snapshot", &first]);
    assert!(
        human_show.contains("location: Altus Plateau"),
        "{human_show}"
    );

    // Rename updates both live snapshots and the trashed snapshot.
    let renamed = fixture.json(&["location", "rename", "ds3", "altus plateau", "Leyndell"]);
    assert_eq!(renamed["location"], "Leyndell");
    assert_eq!(renamed["updated"], 3);
    let shown = fixture.json(&["show-snapshot", &first]);
    assert_eq!(shown["snapshot"]["location"], "Leyndell");
    assert_eq!(shown["metadata"]["location"], "Leyndell");
    assert_eq!(shown["snapshot"]["integrity"], "verified");
    let trash = fixture.json(&["trash", "list", "ds3"]);
    assert_eq!(trash["entries"][0]["summary"]["location"], "Leyndell");

    // Clear removes the location.
    let cleared = fixture.json(&["location", "clear", &first, &second]);
    assert!(cleared["location"].is_null());
    assert!(cleared["snapshots"][0]["location"].is_null());
    assert!(cleared["snapshots"][1]["location"].is_null());
    assert!(
        fixture.json(&["location", "list", "ds3"])["locations"]
            .as_array()
            .unwrap()
            .is_empty()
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
        saves.join(STEAM_ID_DIR).join("DS30000.sl2")
    }

    fn command(&self, args: &[&str]) -> Command {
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
            .env("USERPROFILE", root.join("home"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&self.stdout(&args)).unwrap()
    }

    /// Runs a command that must succeed and returns its stdout verbatim.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.run(args);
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
        String::from_utf8(output.stdout).unwrap()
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
