use anyhow::Result;
use camino::Utf8PathBuf;
use clap::{Parser, Subcommand};
use savecore::{
    Context, SettingsOverrides, api,
    types::{
        ActivityWarning, AutoBackupResult, BackupRequest, CharactersRequest, CopyCharacterRequest,
        QuickRequest, QuickSelection, RestorePlanWarning, RestoreRequest, RestoreResult,
        SnapshotFilter, SnapshotSummary,
    },
    watch::{AutoBackup, AutoBackupEvent, AutoBackupOptions, AutoTrigger},
};
use serde::Serialize;
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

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
        /// File the snapshot in this folder (created if needed).
        #[arg(long)]
        folder: Option<String>,
        /// Free-text in-game location (e.g. "Altus Plateau").
        #[arg(long)]
        location: Option<String>,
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
        /// Restore even though the game is running. Only works at the title
        /// screen, before loading a character.
        #[arg(long)]
        allow_running: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Snapshot the save as a quicksave and make it the current quick slot.
    Quicksave {
        game_slug: String,
        #[arg(long)]
        steam_id64: Option<String>,
    },
    /// Restore the current quick slot. Works with the game at the title
    /// screen: press this before loading the character.
    Quickload {
        game_slug: String,
        /// Restore into this account instead of the quicksave's own.
        #[arg(long)]
        steam_id64: Option<String>,
        /// When a character is loaded, quit the game to the title screen
        /// first (instant quitout) and wait for its save.
        #[arg(long)]
        quit_out: bool,
    },
    /// Quit the running game to the title screen at once (instant
    /// quitout): DS1R, DS2, DS2 SotFS, DS3, Sekiro and Elden Ring, offline
    /// without Easy Anti-Cheat. Does nothing at the title screen.
    Quitout { game_slug: String },
    /// Show the quicksaves, or choose which one quickload restores.
    Quick {
        game_slug: String,
        /// Step to the quicksave before the current one.
        #[arg(long, group = "selection")]
        older: bool,
        /// Step to the quicksave after the current one.
        #[arg(long, group = "selection")]
        newer: bool,
        /// Go back to the newest quicksave.
        #[arg(long, group = "selection")]
        newest: bool,
        /// Quickload this snapshot (any kind) from now on.
        #[arg(long, group = "selection", value_name = "SNAPSHOT")]
        select: Option<String>,
    },
    /// Delete old quick, auto and safety snapshots beyond the `[retention]`
    /// counts, and trash older than `trash_days`. Manual, labeled and filed
    /// snapshots and the current quicksave are kept.
    Prune {
        game_slug: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Set or clear a snapshot's label.
    Label {
        /// Snapshot ID (`<game>/<timestamp>`) or snapshot directory.
        snapshot: String,
        /// New label; omit or pass "" to clear it.
        label: Option<String>,
    },
    /// Watch a game and take auto snapshots when its save changes or it
    /// exits, until Ctrl-C.
    Watch {
        game_slug: String,
        #[arg(long)]
        steam_id64: Option<String>,
        /// Seconds without further save changes before backing up.
        #[arg(long, default_value_t = 3.0, value_name = "SECONDS")]
        debounce: f64,
    },
    /// List snapshots, newest first.
    ListSnapshots {
        game_slug: Option<String>,
        /// Only snapshots in this folder.
        #[arg(long, conflicts_with_all = ["unfiled", "location"])]
        folder: Option<String>,
        /// Only snapshots in no folder.
        #[arg(long, conflicts_with = "location")]
        unfiled: bool,
        /// Only snapshots at this location (across all folders).
        #[arg(long)]
        location: Option<String>,
    },
    /// List the character slots of the live save or a snapshot (Elden Ring,
    /// Sekiro, Dark Souls Remastered, Dark Souls II, Scholar of the First Sin,
    /// Dark Souls III).
    Characters {
        game_slug: String,
        /// Read this snapshot instead of the live save.
        #[arg(long)]
        snapshot: Option<String>,
        /// Save file, e.g. ER0000.co2 for Seamless Co-op (default: the main one).
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        steam_id64: Option<String>,
    },
    /// Copy a character into a slot of the live save, from the live save
    /// itself or from a snapshot. The game must be closed; the live save is
    /// kept as a safety snapshot first.
    CopyCharacter {
        game_slug: String,
        /// Source slot (1 to 10).
        #[arg(long)]
        from_slot: usize,
        /// Destination slot in the live save (1 to 10).
        #[arg(long)]
        to_slot: usize,
        /// Copy from this snapshot instead of the live save.
        #[arg(long)]
        from_snapshot: Option<String>,
        #[arg(long)]
        from_file: Option<String>,
        /// Live save file to write (default: the source file's name).
        #[arg(long)]
        to_file: Option<String>,
        /// Replace the character in the destination slot.
        #[arg(long)]
        replace: bool,
        #[arg(long)]
        steam_id64: Option<String>,
    },
    /// Move a snapshot to the trash (restore it with `trash restore`).
    Delete {
        /// Snapshot ID (`<game>/<timestamp>`).
        snapshot: String,
    },
    /// Deleted snapshots: list, restore or delete them for good.
    #[command(subcommand)]
    Trash(TrashCmd),
    /// A game's snapshot folders.
    #[command(subcommand)]
    Folder(FolderCmd),
    /// A game's snapshot locations.
    #[command(subcommand)]
    Location(LocationCmd),
    /// File a snapshot in a folder (created if needed); omit the folder to
    /// unfile it.
    Move {
        /// Snapshot ID (`<game>/<timestamp>`).
        snapshot: String,
        folder: Option<String>,
    },
    /// Show one snapshot and verify its archive.
    ShowSnapshot { snapshot: String },
    /// Show the effective settings.
    ShowConfig,
    /// Report whether games are running.
    CheckRunning { game_slug: Option<String> },
}

#[derive(Subcommand)]
enum TrashCmd {
    /// List deleted snapshots, most recently deleted first.
    List { game_slug: Option<String> },
    /// Move a deleted snapshot back.
    Restore {
        /// Snapshot ID (`<game>/<timestamp>`), as `trash list` shows it.
        snapshot: String,
    },
    /// Delete snapshots in the trash for good: all (of one game, or every
    /// game), or the ones given with `--id`. Shows what it would delete
    /// unless `--yes` is given.
    Empty {
        game_slug: Option<String>,
        #[arg(long = "id", value_name = "SNAPSHOT")]
        ids: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum FolderCmd {
    /// List a game's folders and how many snapshots each holds.
    List {
        game_slug: String,
    },
    Create {
        game_slug: String,
        name: String,
    },
    /// Rename a folder; renaming onto an existing folder merges them.
    Rename {
        game_slug: String,
        from: String,
        to: String,
    },
    /// Remove a folder. Its snapshots stay, unfiled.
    Remove {
        game_slug: String,
        name: String,
    },
}

#[derive(Subcommand)]
enum LocationCmd {
    /// List a game's locations and how many snapshots each holds.
    List { game_slug: String },
    /// Set the location on one or more snapshots (pass "" to clear).
    Set {
        /// Free-text location (pass "" to clear).
        location: String,
        /// Snapshot ID(s) (`<game>/<timestamp>`).
        #[arg(required = true)]
        snapshots: Vec<String>,
    },
    /// Clear the location on one or more snapshots.
    Clear {
        /// Snapshot ID(s) (`<game>/<timestamp>`).
        #[arg(required = true)]
        snapshots: Vec<String>,
    },
    /// Rename a location across every snapshot of a game (including Trash).
    Rename {
        game_slug: String,
        from: String,
        to: String,
    },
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
            folder,
            location,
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
                    folder,
                    location,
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
            println!("{verb} snapshot {}", result.display_id());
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
                    ..Default::default()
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
            allow_running,
            dry_run,
        } => {
            let result = api::restore_game(
                &ctx,
                &RestoreRequest {
                    game_slug,
                    snapshot,
                    steam_id64,
                    allow_while_running: allow_running,
                },
                dry_run,
            )?;
            if json {
                return print_json(&result);
            }
            print_restore(&result);
        }
        Cmd::Quicksave {
            game_slug,
            steam_id64,
        } => {
            let result = api::quicksave(
                &ctx,
                &QuickRequest {
                    steam_id64,
                    ..QuickRequest::new(game_slug)
                },
            )?;
            if json {
                return print_json(&result);
            }
            println!(
                "quicksaved {}",
                result.backup.snapshot_id.as_deref().unwrap_or("?")
            );
            print_pruned(&result.pruned);
        }
        Cmd::Quickload {
            game_slug,
            steam_id64,
            quit_out,
        } => {
            let result = api::quickload(
                &ctx,
                &QuickRequest {
                    steam_id64,
                    quit_out_first: quit_out,
                    ..QuickRequest::new(game_slug)
                },
            )?;
            if json {
                return print_json(&result);
            }
            if result.quit_out {
                println!("quit out to the title screen");
            }
            print_restore(&result.restore);
            println!("attempt {}", result.attempts);
        }
        Cmd::Quitout { game_slug } => {
            let result = api::quitout(&ctx, &game_slug)?;
            if json {
                return print_json(&result);
            }
            if result.quit_out {
                println!("quit out to the title screen");
            } else {
                println!("no character loaded (title screen or loading); nothing to quit");
            }
        }
        Cmd::Quick {
            game_slug,
            older,
            newer,
            newest,
            select,
        } => {
            let selection = match (older, newer, newest, select) {
                (true, ..) => Some(QuickSelection::Older),
                (_, true, ..) => Some(QuickSelection::Newer),
                (_, _, true, _) => Some(QuickSelection::Newest),
                (.., Some(snapshot)) => Some(QuickSelection::Snapshot(snapshot)),
                _ => None,
            };
            let result = match selection {
                Some(selection) => api::select_quick(&ctx, &game_slug, &selection)?,
                None => api::quick_slots(&ctx, &game_slug)?,
            };
            if json {
                return print_json(&result);
            }
            match (&result.problem, &result.current) {
                (Some(problem), _) => println!("quick slot: {problem}"),
                (_, Some(current)) => println!("quickload restores {current}"),
                _ => println!("no quicksaves for {} yet", result.game_slug),
            }
            for snapshot in &result.quicksaves {
                let marker = if result.current.as_deref() == Some(snapshot.id.as_str()) {
                    "*"
                } else {
                    " "
                };
                print!("{marker} ");
                print_snapshot_line(snapshot);
            }
        }
        Cmd::Prune { game_slug, dry_run } => {
            let result = api::prune(&ctx, game_slug.as_deref(), dry_run)?;
            if json {
                return print_json(&result);
            }
            let verb = if result.dry_run {
                "would delete"
            } else {
                "deleted"
            };
            let retention = result.retention;
            println!(
                "keeping {} quick, {} auto, {} safety snapshot(s) per game (0 = keep all)",
                retention.quick, retention.auto, retention.safety
            );
            if result.removed.is_empty() && result.purged_trash.is_empty() {
                println!("nothing to prune");
            }
            for snapshot in &result.removed {
                print!("{verb} ");
                print_snapshot_line(snapshot);
            }
            for id in &result.purged_trash {
                println!(
                    "emptied from the trash (older than {} days): {id}",
                    retention.trash_days
                );
            }
        }
        Cmd::Label { snapshot, label } => {
            let result = api::label_snapshot(&ctx, &snapshot, label.as_deref())?;
            if json {
                return print_json(&result);
            }
            match &result.label {
                Some(label) => println!("{}: labelled \"{label}\"", result.id),
                None => println!("{}: label cleared", result.id),
            }
        }
        Cmd::Watch {
            game_slug,
            steam_id64,
            debounce,
        } => return watch(ctx, &game_slug, steam_id64, debounce, json),
        Cmd::ListSnapshots {
            game_slug,
            folder,
            unfiled,
            location,
        } => {
            let filter = match (folder, location) {
                (Some(folder), _) => SnapshotFilter::Folder(folder),
                (None, Some(location)) => SnapshotFilter::Location(location),
                (None, None) if unfiled => SnapshotFilter::Unfiled,
                (None, None) => SnapshotFilter::All,
            };
            let result = api::list_snapshots(&ctx, game_slug.as_deref(), &filter)?;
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
        Cmd::Characters {
            game_slug,
            snapshot,
            file,
            steam_id64,
        } => {
            let result = api::list_characters(
                &ctx,
                &CharactersRequest {
                    game_slug,
                    snapshot,
                    file,
                    steam_id64,
                },
            )?;
            if json {
                return print_json(&result);
            }
            let account = result
                .steam_id64
                .as_deref()
                .map(|id| format!(" (account {id})"))
                .unwrap_or_default();
            println!(
                "{} in {}{account}",
                result.file,
                result.snapshot.as_deref().unwrap_or(&result.location),
            );
            if result.files.len() > 1 {
                println!("other files: {}", result.files.join(", "));
            }
            for slot in &result.slots {
                let what = if slot.active {
                    slot.label()
                } else {
                    "empty".to_string()
                };
                let damaged = if slot.active && !slot.checksum_ok {
                    "  (fails its checksum)"
                } else {
                    ""
                };
                println!("  {:>2}. {what}{damaged}", slot.slot);
            }
        }
        Cmd::CopyCharacter {
            game_slug,
            from_slot,
            to_slot,
            from_snapshot,
            from_file,
            to_file,
            replace,
            steam_id64,
        } => {
            let result = api::copy_character(
                &ctx,
                &CopyCharacterRequest {
                    game_slug,
                    from_snapshot,
                    from_file,
                    from_slot,
                    to_file,
                    to_slot,
                    steam_id64,
                    replace,
                },
            )?;
            if json {
                return print_json(&result);
            }
            let name = result.name.as_deref().unwrap_or("the character");
            println!(
                "copied {name} into slot {} of {} ({})",
                result.to_slot, result.file, result.save_dir
            );
            if let Some(replaced) = &result.replaced {
                println!("replaced: {replaced}");
            }
            if let Some((from, to)) = &result.steam_id_changed {
                println!("moved from account {from} to {to}");
            }
            match (&result.safety_backup, &result.current_save_matches) {
                (Some(id), _) => println!("previous save kept as {id}"),
                (None, Some(id)) => println!("previous save was already stored as {id}"),
                (None, None) => {}
            }
        }
        Cmd::Delete { snapshot } => {
            let result = api::delete_snapshot(&ctx, &snapshot)?;
            if json {
                return print_json(&result);
            }
            let days = ctx.settings().retention.trash_days;
            let kept = if days == 0 {
                "until you empty the trash".to_string()
            } else {
                format!("for {days} days")
            };
            println!(
                "moved {} to the trash; it stays there {kept} (savectl trash restore {})",
                result.id, result.id
            );
        }
        Cmd::Trash(TrashCmd::List { game_slug }) => {
            let result = api::list_trash(&ctx, game_slug.as_deref())?;
            if json {
                return print_json(&result);
            }
            if result.entries.is_empty() {
                println!("the trash is empty");
            }
            for entry in &result.entries {
                let when = entry.trashed_at.as_deref().unwrap_or("?");
                let expires = entry
                    .expires_at
                    .as_deref()
                    .map(|at| format!(", deleted for good after {at}"))
                    .unwrap_or_default();
                print_snapshot_line(&entry.summary);
                println!("  trashed {when}{expires}");
            }
        }
        Cmd::Trash(TrashCmd::Restore { snapshot }) => {
            let result = api::restore_from_trash(&ctx, &snapshot)?;
            if json {
                return print_json(&result);
            }
            println!("restored {} from the trash", result.id);
        }
        Cmd::Trash(TrashCmd::Empty {
            game_slug,
            ids,
            yes,
        }) => {
            let ids = (!ids.is_empty()).then_some(ids);
            let result = api::empty_trash(&ctx, game_slug.as_deref(), ids.as_deref(), !yes)?;
            if json {
                return print_json(&result);
            }
            if result.dry_run {
                if result.ids.is_empty() {
                    println!("nothing to delete");
                }
                for id in &result.ids {
                    println!("would delete for good: {id}");
                }
                println!("nothing was deleted; add --yes to delete these permanently");
                return Ok(());
            }
            if result.ids.is_empty() {
                println!("the trash was already empty");
            }
            for id in &result.ids {
                println!("deleted for good: {id}");
            }
        }
        Cmd::Folder(FolderCmd::List { game_slug }) => {
            let result = api::list_folders(&ctx, &game_slug)?;
            if json {
                return print_json(&result);
            }
            for folder in &result.folders {
                println!("{}  ({} snapshot(s))", folder.name, folder.snapshot_count);
            }
            println!("(unfiled: {} snapshot(s))", result.unfiled_count);
        }
        Cmd::Folder(FolderCmd::Create { game_slug, name }) => {
            let result = api::create_folder(&ctx, &game_slug, &name)?;
            if json {
                return print_json(&result);
            }
            println!("folder \"{}\" is ready", result.folder);
        }
        Cmd::Folder(FolderCmd::Rename {
            game_slug,
            from,
            to,
        }) => {
            let result = api::rename_folder(&ctx, &game_slug, &from, &to)?;
            if json {
                return print_json(&result);
            }
            println!("renamed \"{from}\" to \"{}\"", result.folder);
        }
        Cmd::Folder(FolderCmd::Remove { game_slug, name }) => {
            let result = api::remove_folder(&ctx, &game_slug, &name)?;
            if json {
                return print_json(&result);
            }
            println!(
                "removed \"{name}\"; {} snapshot(s) are now unfiled",
                result.unfiled
            );
        }
        Cmd::Location(LocationCmd::List { game_slug }) => {
            let result = api::list_locations(&ctx, &game_slug)?;
            if json {
                return print_json(&result);
            }
            if result.locations.is_empty() {
                println!("no locations for {}", result.game_slug);
            }
            for location in &result.locations {
                println!(
                    "{}  ({} snapshot(s))",
                    location.name, location.snapshot_count
                );
            }
        }
        Cmd::Location(LocationCmd::Set {
            location,
            snapshots,
        }) => {
            let result = api::set_location(&ctx, &snapshots, Some(&location))?;
            if json {
                return print_json(&result);
            }
            match &result.location {
                Some(location) => {
                    for snapshot in &result.snapshots {
                        println!("{}: location set to \"{location}\"", snapshot.id);
                    }
                }
                None => {
                    for snapshot in &result.snapshots {
                        println!("{}: location cleared", snapshot.id);
                    }
                }
            }
        }
        Cmd::Location(LocationCmd::Clear { snapshots }) => {
            let result = api::set_location(&ctx, &snapshots, None)?;
            if json {
                return print_json(&result);
            }
            for snapshot in &result.snapshots {
                println!("{}: location cleared", snapshot.id);
            }
        }
        Cmd::Location(LocationCmd::Rename {
            game_slug,
            from,
            to,
        }) => {
            let result = api::rename_location(&ctx, &game_slug, &from, &to)?;
            if json {
                return print_json(&result);
            }
            println!(
                "renamed \"{from}\" to \"{}\" ({} snapshot(s))",
                result.location, result.updated
            );
        }
        Cmd::Move { snapshot, folder } => {
            let result = api::move_snapshot(&ctx, &snapshot, folder.as_deref())?;
            if json {
                return print_json(&result);
            }
            match &result.folder {
                Some(folder) => println!("{}: filed in \"{folder}\"", result.id),
                None => println!("{}: unfiled", result.id),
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
                if let Some(folder) = &metadata.folder {
                    println!("folder: {folder}");
                }
                if let Some(location) = &metadata.location {
                    println!("location: {location}");
                }
                if metadata.attempts > 0 {
                    println!("attempts: {}", metadata.attempts);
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
            let retention = result.retention;
            println!(
                "retention: quick {}, auto {}, safety {} (0 = keep all)",
                retention.quick, retention.auto, retention.safety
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

fn print_restore(result: &RestoreResult) {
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
        println!("previous save kept as {}", backup.display_id());
    } else if let Some(id) = &result.current_save_matches {
        println!("previous save was already in {id}");
    }
    print_pruned(&result.pruned);
    print_plan_warnings(&plan.warnings);
    print_activity(&plan.activity_warnings);
}

fn print_pruned(pruned: &[String]) {
    for id in pruned {
        println!("pruned {id}");
    }
}

/// Runs auto-backup in the foreground until Ctrl-C. With `--json`, prints
/// one JSON object per event (JSON lines).
fn watch(
    ctx: Context,
    game_slug: &str,
    steam_id64: Option<String>,
    debounce: f64,
    json: bool,
) -> Result<()> {
    let debounce = Duration::try_from_secs_f64(debounce)
        .map_err(|_| anyhow::anyhow!("--debounce must be a non-negative number of seconds"))?;
    let (service, events) = AutoBackup::start(
        ctx,
        game_slug,
        AutoBackupOptions {
            steam_id64,
            debounce,
            ..Default::default()
        },
    )?;
    let (stop_tx, stop_rx) = mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = stop_tx.send(());
    })?;
    let mut service = Some(service);
    loop {
        if stop_rx.try_recv().is_ok()
            && let Some(service) = service.take()
        {
            // Waits for a backup in progress, then emits `Stopped`.
            service.stop();
        }
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => {
                let stopped = matches!(event, AutoBackupEvent::Stopped);
                if json {
                    print_json_line(&WatchEvent::from(&event))?;
                } else {
                    print_watch_event(&event);
                }
                if stopped {
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn print_watch_event(event: &AutoBackupEvent) {
    let time = chrono::Local::now().format("%H:%M:%S");
    match event {
        AutoBackupEvent::Watching {
            save_dir,
            game_running,
        } => {
            println!("[{time}] watching {save_dir} (Ctrl-C to stop)");
            if *game_running {
                println!("[{time}] the game is running");
            }
        }
        AutoBackupEvent::SaveChanged => println!("[{time}] save changed"),
        AutoBackupEvent::GameStarted => println!("[{time}] game started"),
        AutoBackupEvent::GameExited => println!("[{time}] game exited"),
        AutoBackupEvent::Backup { trigger, result } => {
            match (&result.snapshot, &result.unchanged_since) {
                (Some(backup), _) => println!(
                    "[{time}] created {} ({trigger:?})",
                    backup.snapshot_id.as_deref().unwrap_or("?")
                ),
                (None, Some(id)) => println!("[{time}] unchanged since {id} ({trigger:?})"),
                (None, None) => {}
            }
            print_pruned(&result.pruned);
        }
        AutoBackupEvent::Error { message, .. } => eprintln!("[{time}] error: {message}"),
        AutoBackupEvent::Stopped => println!("[{time}] stopped"),
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum WatchEvent<'a> {
    Watching {
        save_dir: &'a str,
        game_running: bool,
    },
    SaveChanged,
    GameStarted,
    GameExited,
    Backup {
        trigger: &'static str,
        result: &'a AutoBackupResult,
    },
    Error {
        message: &'a str,
    },
    Stopped,
}

impl<'a> From<&'a AutoBackupEvent> for WatchEvent<'a> {
    fn from(event: &'a AutoBackupEvent) -> Self {
        match event {
            AutoBackupEvent::Watching {
                save_dir,
                game_running,
            } => Self::Watching {
                save_dir: save_dir.as_str(),
                game_running: *game_running,
            },
            AutoBackupEvent::SaveChanged => Self::SaveChanged,
            AutoBackupEvent::GameStarted => Self::GameStarted,
            AutoBackupEvent::GameExited => Self::GameExited,
            AutoBackupEvent::Backup { trigger, result } => Self::Backup {
                trigger: match trigger {
                    AutoTrigger::Started => "started",
                    AutoTrigger::SaveChanged => "save_changed",
                    AutoTrigger::GameExited => "game_exited",
                },
                result,
            },
            AutoBackupEvent::Error { message, .. } => Self::Error { message },
            AutoBackupEvent::Stopped => Self::Stopped,
        }
    }
}

fn print_json_line<T: Serialize>(value: &T) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    writeln!(stdout)?;
    stdout.flush()?;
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
    let folder = snapshot
        .folder
        .as_deref()
        .map(|folder| format!("  [{folder}]"))
        .unwrap_or_default();
    let location = snapshot
        .location
        .as_deref()
        .map(|location| format!("  @ {location}"))
        .unwrap_or_default();
    let attempts = match snapshot.attempts {
        0 => String::new(),
        1 => "  (1 attempt)".to_string(),
        n => format!("  ({n} attempts)"),
    };
    println!("{}  {kind}{label}{folder}{location}{attempts}", snapshot.id);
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
