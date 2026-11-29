//! The application boundary shared by `savectl` and `saveui`. Every function
//! takes a [`Context`]; nothing here prints or reads the environment.

use crate::{backup, context::Context, process, resolve, restore, snapshot, types::*};

pub fn detect_games(ctx: &Context) -> anyhow::Result<DetectGamesResult> {
    let processes = ctx.processes().running_processes()?;
    let mut games = Vec::new();
    for manifest in ctx.manifests() {
        let Some(app) = manifest
            .steam_appid()
            .and_then(|appid| ctx.steam().apps.get(&appid))
        else {
            continue;
        };
        games.push(DetectGame {
            name: manifest.name.clone(),
            slug: manifest.slug.clone(),
            steam_appid: Some(app.appid),
            installed_name: Some(app.name.clone()),
            install_dir: Some(app.install_dir.to_string()),
            save_candidates: resolve::resolve_save_candidates(manifest, Some(app), None)?,
            activity_warnings: process::game_activity_from_processes(manifest, &processes).warnings,
        });
    }
    Ok(DetectGamesResult { games })
}

pub fn backup_game(ctx: &Context, request: &BackupRequest) -> anyhow::Result<BackupResult> {
    let _lock = (!request.dry_run)
        .then(|| ctx.lock_backup_root())
        .transpose()?;
    backup::backup(ctx, request)
}

pub fn plan_restore(ctx: &Context, request: &RestoreRequest) -> anyhow::Result<RestorePlanResult> {
    restore::plan(ctx, request)
}

/// Restores a snapshot. Blocking plan warnings abort before anything is
/// written; the current save files are snapshotted first whenever the
/// restore would overwrite them.
pub fn restore_game(
    ctx: &Context,
    request: &RestoreRequest,
    dry_run: bool,
) -> anyhow::Result<RestoreResult> {
    let _lock = (!dry_run).then(|| ctx.lock_backup_root()).transpose()?;
    restore::restore(ctx, request, dry_run)
}

pub fn list_snapshots(
    ctx: &Context,
    game_slug: Option<&str>,
) -> anyhow::Result<ListSnapshotsResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    let backup_root = &ctx.settings().backup_root;
    Ok(ListSnapshotsResult {
        backup_root: backup_root.to_string(),
        snapshots: snapshot::list(backup_root, game_slug)?,
    })
}

/// Describes one snapshot, verifying its archive checksum.
pub fn show_snapshot(ctx: &Context, reference: &str) -> anyhow::Result<ShowSnapshotResult> {
    let backup_root = &ctx.settings().backup_root;
    let dir = snapshot::resolve_reference(backup_root, reference)?;
    let (mut summary, metadata) = snapshot::summarize(backup_root, &dir);
    if let Some(metadata) = &metadata
        && summary.archive_size.is_some()
    {
        let actual = crate::archive::sha256_file(&dir.join(snapshot::PAYLOAD_FILE))?;
        summary.integrity = if actual == metadata.archive_sha256 {
            SnapshotIntegrity::Verified
        } else {
            SnapshotIntegrity::Mismatch
        };
    }
    Ok(ShowSnapshotResult {
        snapshot: summary,
        metadata,
    })
}

pub fn effective_settings(ctx: &Context) -> EffectiveSettingsResult {
    let settings = ctx.settings();
    EffectiveSettingsResult {
        config_path: settings.config_path.as_ref().map(ToString::to_string),
        config_loaded: settings.config_loaded,
        backup_root: settings.backup_root.to_string(),
        steam_root_override: settings
            .steam_root_override
            .as_ref()
            .map(ToString::to_string),
        manifests_path: settings.manifests_path.as_ref().map(ToString::to_string),
        manifests_loaded: ctx.manifests_overridden(),
    }
}

pub fn check_game_activity(
    ctx: &Context,
    game_slug: Option<&str>,
) -> anyhow::Result<CheckGameActivityResult> {
    if let Some(slug) = game_slug {
        ctx.game(slug)?;
    }
    process::check_game_activity(ctx.manifests(), game_slug, ctx.processes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        snapshot::{METADATA_FILE, PAYLOAD_FILE, SnapshotKind},
        test_support::{Fixture, STEAM_ID, write_raw_zip},
    };
    use std::fs;

    fn backup(fixture: &Fixture) -> BackupResult {
        backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn restore_request(snapshot: &str) -> RestoreRequest {
        RestoreRequest {
            game_slug: "ds3".into(),
            snapshot: snapshot.into(),
            steam_id64: None,
        }
    }

    #[test]
    fn detect_lists_installed_games_with_activity() {
        let fixture = Fixture::ds3();
        let result = detect_games(&fixture.ctx_running("DarkSoulsIII.exe")).unwrap();

        assert_eq!(result.games.len(), 1);
        assert_eq!(result.games[0].slug, "ds3");
        assert_eq!(result.games[0].activity_warnings.len(), 1);
    }

    #[test]
    fn backup_writes_versioned_metadata_and_only_save_files() {
        let fixture = Fixture::ds3();
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        fs::write(fixture.save_dir.join("GraphicsConfig.xml"), b"gfx").unwrap();

        let result = backup(&fixture);

        let dir = camino::Utf8PathBuf::from(&result.snapshot_dir);
        assert!(dir.starts_with(&fixture.backup_root));
        assert_eq!(
            result.snapshot_id.as_deref(),
            Some(dir.strip_prefix(&fixture.backup_root).unwrap().as_str())
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(METADATA_FILE)).unwrap()).unwrap();
        assert_eq!(metadata["format_version"], 1);
        assert_eq!(metadata["kind"], "manual");
        assert_eq!(metadata["steam_id64"], STEAM_ID);
        assert_eq!(metadata["files"][0]["path"], "DS30000.sl2");
        assert!(
            metadata["files"][0]["sha256"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );
        assert!(
            !metadata.to_string().contains(fixture.backup_root.as_str()),
            "no absolute backup-root paths"
        );
        let inventory = crate::archive::inventory(&dir.join(PAYLOAD_FILE)).unwrap();
        assert_eq!(
            inventory
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            ["DS30000.sl2"]
        );
    }

    #[test]
    fn backup_dry_run_writes_nothing() {
        let fixture = Fixture::ds3();
        let result = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(result.dry_run);
        assert!(result.metadata.is_none());
        assert_eq!(result.files.len(), 1);
        assert!(!fixture.backup_root.exists());
    }

    #[test]
    fn backup_uses_secondary_steam_library() {
        let fixture = Fixture::ds3_in_secondary_library();
        let result = backup(&fixture);
        assert!(
            result
                .source_save_path
                .starts_with(fixture.save_dir.as_str())
        );
    }

    #[test]
    fn backup_out_dir_writes_a_complete_snapshot_that_restores() {
        let fixture = Fixture::ds3();
        let out = fixture.dir.join("exported");
        let result = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                out_dir: Some(out.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.snapshot_id, None);
        assert!(out.join(METADATA_FILE).is_file());

        fs::write(fixture.save_file(), b"changed").unwrap();
        restore_game(&fixture.ctx(), &restore_request(out.as_str()), false).unwrap();
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
    }

    #[test]
    fn backup_with_no_save_files_fails() {
        let fixture = Fixture::ds3();
        fs::remove_file(fixture.save_file()).unwrap();
        fs::write(fixture.save_dir.join("unrelated.txt"), b"x").unwrap();

        let err = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("no save"), "{err}");
    }

    #[test]
    fn unknown_game_lists_known_slugs() {
        let fixture = Fixture::ds3();
        let err = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "nope".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("known games"));
    }

    #[test]
    fn plan_restore_from_a_fresh_backup_is_clean() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);

        let plan = plan_restore(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
        )
        .unwrap();

        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        assert_eq!(plan.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(
            plan.files_to_restore,
            vec![RestoreFile {
                path: "DS30000.sl2".into(),
                size: 9,
                action: RestoreAction::Overwrite
            }]
        );
        assert_eq!(
            plan.restore_destination_path.as_deref(),
            Some(fixture.save_dir.as_str())
        );
        assert!(plan.safety_backup_planned);
    }

    #[test]
    fn restoring_into_another_account_warns_without_blocking() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second live save");
        let backup = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: Some(STEAM_ID.into()),
                ..Default::default()
            },
        )
        .unwrap();
        let request = RestoreRequest {
            steam_id64: Some("76561198000000001".into()),
            ..restore_request(backup.snapshot_id.as_deref().unwrap())
        };

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(
            plan.restore_destination_path.as_deref(),
            Some(other.as_str())
        );
        assert_eq!(plan.warnings, vec![RestorePlanWarning::SteamIdMismatch]);
        assert!(plan.blocking_warnings.is_empty());
        assert!(
            RestorePlanWarning::SteamIdMismatch
                .message()
                .contains("different Steam account")
        );

        restore_game(&fixture.ctx(), &request, false).unwrap();
        assert_eq!(fs::read(other.join("DS30000.sl2")).unwrap(), b"fake save");
    }

    #[test]
    fn steam_cloud_managed_target_warns_without_blocking() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        let request = restore_request(backup.snapshot_id.as_deref().unwrap());

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(
            plan.warnings,
            vec![RestorePlanWarning::SteamCloudMayOverwrite]
        );
        assert!(plan.blocking_warnings.is_empty());
        let message = RestorePlanWarning::SteamCloudMayOverwrite.message();
        assert!(message.contains("Steam Cloud") && message.contains("title screen"));

        restore_game(&fixture.ctx(), &request, false).unwrap();
    }

    #[test]
    fn plan_restore_reports_missing_snapshot() {
        let fixture = Fixture::ds3();
        let err = plan_restore(&fixture.ctx(), &restore_request("ds3/does-not-exist")).unwrap_err();
        assert!(err.to_string().contains("snapshot not found"));
    }

    #[test]
    fn plan_restore_warns_when_game_is_not_installed() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::remove_file(fixture.steam_root.join("steamapps/appmanifest_374320.acf")).unwrap();

        let plan = plan_restore(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
        )
        .unwrap();

        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::GameNotCurrentlyDetected)
        );
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::NoRestoreTargetResolved)
        );
        assert!(plan.restore_destination_path.is_none());
    }

    #[test]
    fn ambiguous_target_blocks_restore_without_writing() {
        let fixture = Fixture::ds3();
        let other = fixture.add_steam_account("76561198000000001", b"second live save");
        let backup = backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: Some(STEAM_ID.into()),
                ..Default::default()
            },
        )
        .unwrap();
        let snapshot = backup.snapshot_id.unwrap();

        let plan = plan_restore(&fixture.ctx(), &restore_request(&snapshot)).unwrap();
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::MultipleCandidateTargets)
        );
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::AmbiguousSteamId)
        );

        let err = restore_game(&fixture.ctx(), &restore_request(&snapshot), false).unwrap_err();
        assert!(err.to_string().contains("restore blocked"));
        assert_eq!(
            fs::read(other.join("DS30001.sl2")).unwrap(),
            b"second live save"
        );
    }

    #[test]
    fn explicit_steam_id_for_new_account_creates_the_directory() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let request = RestoreRequest {
            steam_id64: Some("76561198000000001".into()),
            ..restore_request(backup.snapshot_id.as_deref().unwrap())
        };

        let plan = plan_restore(&fixture.ctx(), &request).unwrap();
        assert_eq!(
            plan.warnings,
            vec![
                RestorePlanWarning::SaveDirMissing,
                RestorePlanWarning::SteamIdMismatch
            ]
        );
        assert!(plan.blocking_warnings.is_empty());
        assert!(!plan.safety_backup_planned);

        let result = restore_game(&fixture.ctx(), &request, false).unwrap();
        assert!(result.safety_backup.is_none());
        // DS3 names account folders with the hex SteamID64.
        let new_dir = fixture.save_dir.with_file_name("01100001025e4c01");
        assert_eq!(fs::read(new_dir.join("DS30000.sl2")).unwrap(), b"fake save");
    }

    #[test]
    fn restore_overwrites_saves_keeps_other_files_and_takes_safety_backup() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_file(), b"current save").unwrap();
        fs::write(fixture.save_dir.join("steam_autocloud.vdf"), b"steam").unwrap();
        fs::write(fixture.save_dir.join("DS30001.sl2"), b"newer slot").unwrap();

        let result = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap();

        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"fake save");
        assert_eq!(
            fs::read(fixture.save_dir.join("steam_autocloud.vdf")).unwrap(),
            b"steam"
        );
        assert_eq!(
            fs::read(fixture.save_dir.join("DS30001.sl2")).unwrap(),
            b"newer slot"
        );
        let safety = result.safety_backup.unwrap();
        let safety_meta = safety.metadata.unwrap();
        assert_eq!(safety_meta.kind, SnapshotKind::Safety);
        assert_eq!(
            safety_meta.label.as_deref(),
            Some(format!("before restoring {}", backup.snapshot_id.unwrap()).as_str())
        );
        let saved = crate::archive::read_entries(
            &camino::Utf8PathBuf::from(&safety.snapshot_dir).join(PAYLOAD_FILE),
            &["DS30000.sl2", "DS30001.sl2"],
        )
        .unwrap();
        assert_eq!(saved[0].1, b"current save");
        assert_eq!(saved[1].1, b"newer slot");
    }

    #[test]
    fn restore_dry_run_writes_nothing() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        fs::write(fixture.save_file(), b"current save").unwrap();

        let result = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            true,
        )
        .unwrap();

        assert!(result.dry_run && result.safety_backup.is_none());
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"current save");
        assert_eq!(
            list_snapshots(&fixture.ctx(), None)
                .unwrap()
                .snapshots
                .len(),
            1
        );
    }

    #[test]
    fn tampered_archive_blocks_restore() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        write_raw_zip(
            &camino::Utf8PathBuf::from(&backup.snapshot_dir).join(PAYLOAD_FILE),
            &[("DS30000.sl2", b"tampered")],
        );
        fs::write(fixture.save_file(), b"live save").unwrap();

        let err = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap_err();

        assert!(err.to_string().contains("checksum"), "{err}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"live save");
    }

    #[test]
    fn archive_path_traversal_is_rejected_before_writing() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        write_raw_zip(&dir.join(PAYLOAD_FILE), &[("../escape.sl2", b"escape")]);
        fixture.rewrite_archive_hash(&dir);
        fs::write(fixture.save_file(), b"live save").unwrap();

        let err = restore_game(
            &fixture.ctx(),
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
            false,
        )
        .unwrap_err();

        assert!(err.to_string().contains("unsafe zip entry path"), "{err}");
        assert_eq!(fs::read(fixture.save_file()).unwrap(), b"live save");
        assert!(
            !fixture
                .save_dir
                .parent()
                .unwrap()
                .join("escape.sl2")
                .exists()
        );
    }

    #[test]
    fn snapshot_for_another_game_is_blocked() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        write_raw_zip(&dir.join(PAYLOAD_FILE), &[("notes.txt", b"not a save")]);
        fixture.rewrite_archive_hash(&dir);

        let plan = plan_restore(&fixture.ctx(), &restore_request(dir.as_str())).unwrap();
        assert!(
            plan.warnings
                .contains(&RestorePlanWarning::SnapshotAppearsIncompatible)
        );
        assert_eq!(plan.skipped_files, vec!["notes.txt"]);
    }

    #[test]
    fn activity_is_reported_but_does_not_block() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let ctx = fixture.ctx_running("DarkSoulsIII.exe");

        let plan = plan_restore(
            &ctx,
            &restore_request(backup.snapshot_id.as_deref().unwrap()),
        )
        .unwrap();
        assert_eq!(plan.activity_warnings.len(), 1);
        assert!(plan.blocking_warnings.is_empty());
        let backup = backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(backup.activity_warnings.len(), 1);
    }

    #[test]
    fn listing_is_newest_first_filters_by_game_and_does_not_hash() {
        let fixture = Fixture::ds3();
        let first = backup(&fixture);
        let second = backup(&fixture);
        fs::create_dir_all(fixture.backup_root.join("elden-ring/20000101T000000.000Z")).unwrap();

        let all = list_snapshots(&fixture.ctx(), None).unwrap();
        assert_eq!(all.snapshots.len(), 3);
        let ds3 = list_snapshots(&fixture.ctx(), Some("ds3"))
            .unwrap()
            .snapshots;
        assert_eq!(
            ds3.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            [second.snapshot_id.unwrap(), first.snapshot_id.unwrap()]
        );
        assert!(
            ds3.iter()
                .all(|s| s.integrity == SnapshotIntegrity::Unchecked)
        );
        assert_eq!(ds3[0].kind, Some(SnapshotKind::Manual));
    }

    #[test]
    fn incomplete_snapshot_lists_with_warning_and_cannot_be_restored() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let dir = camino::Utf8PathBuf::from(&backup.snapshot_dir);
        fs::remove_file(dir.join(METADATA_FILE)).unwrap();
        let id = backup.snapshot_id.unwrap();

        let listed = list_snapshots(&fixture.ctx(), None).unwrap().snapshots;
        assert_eq!(listed[0].warnings, vec![SnapshotWarning::MissingMetadata]);
        assert_eq!(listed[0].integrity, SnapshotIntegrity::Unavailable);
        let err = plan_restore(&fixture.ctx(), &restore_request(&id)).unwrap_err();
        assert!(err.to_string().contains("incomplete snapshot"));
    }

    #[test]
    fn show_snapshot_verifies_the_archive() {
        let fixture = Fixture::ds3();
        let backup = backup(&fixture);
        let id = backup.snapshot_id.unwrap();

        let shown = show_snapshot(&fixture.ctx(), &id).unwrap();
        assert_eq!(shown.snapshot.integrity, SnapshotIntegrity::Verified);
        assert_eq!(shown.metadata.unwrap().files.len(), 1);

        write_raw_zip(
            &camino::Utf8PathBuf::from(&backup.snapshot_dir).join(PAYLOAD_FILE),
            &[("DS30000.sl2", b"x")],
        );
        assert_eq!(
            show_snapshot(&fixture.ctx(), &id)
                .unwrap()
                .snapshot
                .integrity,
            SnapshotIntegrity::Mismatch
        );
    }

    #[test]
    fn settings_reflect_the_fixture_environment() {
        let fixture = Fixture::ds3();
        let settings = effective_settings(&fixture.ctx());
        assert_eq!(settings.backup_root, fixture.backup_root.to_string());
        assert_eq!(
            settings.steam_root_override.as_deref(),
            Some(fixture.steam_root.as_str())
        );
        assert!(!settings.config_loaded);
    }
}
