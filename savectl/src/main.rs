use anyhow::Result;
use camino::Utf8PathBuf;
use clap::{Parser, Subcommand};
use savecore::{
    Context, SettingsOverrides, api,
    types::{ActivityWarning, BackupRequest, RestorePlanWarning, RestoreRequest, SnapshotSummary},
};
use serde::Serialize;
use std::{io, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "savectl",
    version,
    about = "Save manager for Souls and Souls-like games"
)]
struct Cli {
    /// Write command results as JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Config file to use instead of the default location.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<Utf8PathBuf>,
    /// Backup root to use instead of the configured one.
    #[arg(long, global = true, value_name = "DIR")]
    backup_root: Option<Utf8PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List installed games and where their saves are.
    Detect,
    /// Snapshot a game's save files.
    Backup {
        game_slug: String,
        /// Short name shown in snapshot listings.
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        /// Write the snapshot into this directory instead of the backup root.
        #[arg(long, value_name = "DIR")]
        out: Option<Utf8PathBuf>,
        #[arg(long)]
        steam_id64: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show what a restore would do, without writing anything.
    PlanRestore {
        game_slug: String,
        /// Snapshot ID (`<game>/<timestamp>`) or snapshot directory.
        snapshot: String,
        #[arg(long)]
        steam_id64: Option<String>,
    },
    /// Restore a snapshot over the game's current save files.
    Restore {
        game_slug: String,
        /// Snapshot ID (`<game>/<timestamp>`) or snapshot directory.
        snapshot: String,
        #[arg(long)]
        steam_id64: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// List snapshots, newest first.
    ListSnapshots { game_slug: Option<String> },
    /// Show one snapshot and verify its archive.
    ShowSnapshot { snapshot: String },
    /// Show the effective settings.
    ShowConfig,
    /// Report whether games are running.
    CheckRunning { game_slug: Option<String> },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if json {
                print_json_error(&error);
            } else {
                eprintln!("error: {error:#}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let ctx = Context::load(SettingsOverrides {
        config_path: cli.config,
        backup_root: cli.backup_root,
        steam_root: None,
    })?;
    let json = cli.json;

    match cli.cmd {
        Cmd::Detect => {
            let result = api::detect_games(&ctx)?;
            if json {
                return print_json(&result);
            }
            if result.games.is_empty() {
                println!("no supported games found");
            }
            for game in result.games {
                println!("{} ({})", game.name, game.slug);
                for candidate in game
                    .save_candidates
                    .iter()
                    .filter(|candidate| candidate.exists)
                {
                    println!("  saves: {}", candidate.path);
                }
                print_activity(&game.activity_warnings);
            }
        }
        Cmd::Backup {
            game_slug,
            label,
            notes,
            out,
            steam_id64,
            dry_run,
        } => {
            let result = api::backup_game(
                &ctx,
                &BackupRequest {
                    game_slug,
                    steam_id64,
                    label,
                    notes,
                    out_dir: out.map(|path| path.to_string()),
                    dry_run,
                    ..Default::default()
                },
            )?;
            if json {
                return print_json(&result);
            }
            let verb = if result.dry_run {
                "would create"
            } else {
                "created"
            };
            println!(
                "{verb} snapshot {}",
                result
                    .snapshot_id
                    .as_deref()
                    .unwrap_or(&result.snapshot_dir)
            );
            println!("from: {}", result.source_save_path);
            for file in &result.files {
                println!("  {} ({} bytes)", file.path, file.size);
            }
            print_activity(&result.activity_warnings);
        }
        Cmd::PlanRestore {
            game_slug,
            snapshot,
            steam_id64,
        } => {
            let plan = api::plan_restore(
                &ctx,
                &RestoreRequest {
                    game_slug,
                    snapshot,
                    steam_id64,
                },
            )?;
            if json {
                return print_json(&plan);
            }
            println!(
                "restore plan for {} from {}",
                plan.target_game_slug, plan.snapshot.id
            );
            println!(
                "destination: {}",
                plan.restore_destination_path
                    .as_deref()
                    .unwrap_or("unresolved")
            );
            for file in &plan.files_to_restore {
                println!("  {:?} {} ({} bytes)", file.action, file.path, file.size);
            }
            for skipped in &plan.skipped_files {
                println!("  skip {skipped} (not a save file)");
            }
            if plan.safety_backup_planned {
                println!("the current save files will be backed up first");
            }
            print_plan_warnings(&plan.warnings);
            print_activity(&plan.activity_warnings);
        }
        Cmd::Restore {
            game_slug,
            snapshot,
            steam_id64,
            dry_run,
        } => {
            let result = api::restore_game(
                &ctx,
                &RestoreRequest {
                    game_slug,
                    snapshot,
                    steam_id64,
                },
                dry_run,
            )?;
            if json {
                return print_json(&result);
            }
            let plan = &result.plan;
            let verb = if result.dry_run {
                "would restore"
            } else {
                "restored"
            };
            println!(
                "{verb} {} file(s) from {} into {}",
                plan.files_to_restore.len(),
                plan.snapshot.id,
                plan.restore_destination_path.as_deref().unwrap_or("?")
            );
            if let Some(backup) = &result.safety_backup {
                println!(
                    "previous save kept as {}",
                    backup
                        .snapshot_id
                        .as_deref()
                        .unwrap_or(&backup.snapshot_dir)
                );
            }
            print_plan_warnings(&plan.warnings);
            print_activity(&plan.activity_warnings);
        }
        Cmd::ListSnapshots { game_slug } => {
            let result = api::list_snapshots(&ctx, game_slug.as_deref())?;
            if json {
                return print_json(&result);
            }
            if result.snapshots.is_empty() {
                println!("no snapshots in {}", result.backup_root);
            }
            for snapshot in &result.snapshots {
                print_snapshot_line(snapshot);
            }
        }
        Cmd::ShowSnapshot { snapshot } => {
            let result = api::show_snapshot(&ctx, &snapshot)?;
            if json {
                return print_json(&result);
            }
            let summary = &result.snapshot;
            println!("snapshot: {}", summary.id);
            println!("dir: {}", summary.dir);
            println!("integrity: {:?}", summary.integrity);
            if let Some(metadata) = &result.metadata {
                println!("game: {} ({})", metadata.game_name, metadata.game_slug);
                println!("created: {}", metadata.created_at);
                println!("kind: {:?}", metadata.kind);
                if let Some(label) = &metadata.label {
                    println!("label: {label}");
                }
                if let Some(notes) = &metadata.notes {
                    println!("notes: {notes}");
                }
                println!(
                    "steam id: {}",
                    metadata.steam_id64.as_deref().unwrap_or("none")
                );
                println!("from: {}", metadata.source_path);
                for file in &metadata.files {
                    println!("  {} ({} bytes)", file.path, file.size);
                }
            }
            for warning in &summary.warnings {
                println!("warning: {warning:?}");
            }
        }
        Cmd::ShowConfig => {
            let result = api::effective_settings(&ctx);
            if json {
                return print_json(&result);
            }
            println!(
                "config: {}",
                result.config_path.as_deref().unwrap_or("none")
            );
            println!("config loaded: {}", result.config_loaded);
            println!("backup root: {}", result.backup_root);
            println!(
                "steam root override: {}",
                result.steam_root_override.as_deref().unwrap_or("none")
            );
            println!(
                "game manifest override: {}{}",
                result.manifests_path.as_deref().unwrap_or("none"),
                if result.manifests_loaded {
                    " (loaded)"
                } else {
                    " (not present)"
                }
            );
        }
        Cmd::CheckRunning { game_slug } => {
            let result = api::check_game_activity(&ctx, game_slug.as_deref())?;
            if json {
                return print_json(&result);
            }
            for game in result.games {
                if game.running_processes.is_empty() {
                    println!("{}: not running", game.game_slug);
                } else {
                    let processes = game
                        .running_processes
                        .iter()
                        .map(|process| format!("{} (pid {})", process.executable, process.pid))
                        .collect::<Vec<_>>();
                    println!("{}: running {}", game.game_slug, processes.join(", "));
                }
            }
        }
    }
    Ok(())
}

fn print_snapshot_line(snapshot: &SnapshotSummary) {
    let kind = snapshot
        .kind
        .map(|kind| format!("{kind:?}").to_lowercase())
        .unwrap_or_else(|| "?".into());
    let label = snapshot
        .label
        .as_deref()
        .map(|label| format!("  \"{label}\""))
        .unwrap_or_default();
    println!("{}  {kind}{label}", snapshot.id);
    if !snapshot.warnings.is_empty() {
        println!("  warnings: {:?}", snapshot.warnings);
    }
}

fn print_plan_warnings(warnings: &[RestorePlanWarning]) {
    for warning in warnings {
        let level = if warning.blocks_restore_execution() {
            "blocked"
        } else {
            "note"
        };
        println!("{level}: {}", warning.message());
    }
}

fn print_activity(warnings: &[ActivityWarning]) {
    for warning in warnings {
        let ActivityWarning::GameAppearsRunning { processes } = warning;
        let names = processes
            .iter()
            .map(|process| process.executable.as_str())
            .collect::<Vec<_>>();
        println!(
            "warning: the game appears to be running ({})",
            names.join(", ")
        );
    }
}

#[derive(Serialize)]
struct JsonError {
    error: JsonErrorBody,
}

#[derive(Serialize)]
struct JsonErrorBody {
    message: String,
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    serde_json::to_writer_pretty(io::stdout().lock(), value)?;
    println!();
    Ok(())
}

fn print_json_error(error: &anyhow::Error) {
    let output = JsonError {
        error: JsonErrorBody {
            message: format!("{error:#}"),
        },
    };
    if serde_json::to_writer_pretty(io::stderr().lock(), &output).is_ok() {
        eprintln!();
    }
}
