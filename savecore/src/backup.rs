use crate::{
    context::{Context, Game},
    process, resolve,
    snapshot::{self, FORMAT_VERSION, PAYLOAD_FILE, SnapshotMetadata},
    stable::{self, StableFiles},
    store::{Location, LockedSnapshotStore},
    types::{BackupRequest, BackupResult, ResolvedSaveCandidate},
};
use anyhow::{Context as _, bail};
use camino::{Utf8Path, Utf8PathBuf};
use chrono::SecondsFormat;
use glob::Pattern;
use std::fs;
use walkdir::WalkDir;

/// Prefix of the temporary files restore writes into a save directory.
pub(crate) const TEMP_PREFIX: &str = ".soft-souls-";

/// Backs up the game's save files. `store` is the backup-root lock, which
/// every backup but a dry run needs.
pub(crate) fn backup(
    ctx: &Context,
    store: Option<&LockedSnapshotStore<'_>>,
    request: &BackupRequest,
) -> anyhow::Result<BackupResult> {
    let game = ctx.game(&request.game_slug)?;
    let (selected, candidates) = resolve_source(ctx, &game, request.steam_id64.as_deref())?;
    let current = read_current(ctx, &game, &selected)?;
    write_snapshot(ctx, store, &game, &selected, &candidates, request, current)
}

/// Picks the save directory to back up from: the existing candidate with
/// the most save files. Returns it and all candidates.
pub(crate) fn resolve_source(
    ctx: &Context,
    game: &Game<'_>,
    steam_id64: Option<&str>,
) -> anyhow::Result<(ResolvedSaveCandidate, Vec<ResolvedSaveCandidate>)> {
    let manifest = game.manifest;
    ensure_installed(game)?;
    let candidates =
        resolve::resolve_save_candidates(manifest, game.steam_app, steam_id64, ctx.environment())?;
    let Some(selected) = resolve::select_best_candidate(&candidates) else {
        let attempted = candidates
            .iter()
            .map(|candidate| candidate.path.as_str())
            .collect::<Vec<_>>();
        bail!(
            "no save directory found for '{}'; looked in: {}",
            manifest.slug,
            if attempted.is_empty() {
                "nowhere (no matching save location)".to_string()
            } else {
                attempted.join(", ")
            }
        );
    };
    Ok((selected.clone(), candidates))
}

/// Reads the save files in `source` in a consistent state (see
/// [`crate::stable`]). Fails when there are none.
pub(crate) fn read_current(
    ctx: &Context,
    game: &Game<'_>,
    source: &ResolvedSaveCandidate,
) -> anyhow::Result<StableFiles> {
    let patterns = &game.manifest.patterns;
    let dir = Utf8Path::new(&source.path);
    let current = stable::read_save_files(dir, patterns, ctx.stable_read())?;
    if current.files.is_empty() {
        bail!("no save files matching {} in {dir}", patterns.join(", "));
    }
    Ok(current)
}

/// Snapshots `current`, the save files read from `source` (one of
/// `candidates`).
pub(crate) fn write_snapshot(
    ctx: &Context,
    store: Option<&LockedSnapshotStore<'_>>,
    game: &Game<'_>,
    source: &ResolvedSaveCandidate,
    candidates: &[ResolvedSaveCandidate],
    request: &BackupRequest,
    current: StableFiles,
) -> anyhow::Result<BackupResult> {
    let manifest = game.manifest;
    let selected = source;
    let source = Utf8PathBuf::from(&selected.path);
    let StableFiles { contents, files } = current;
    let activity_warnings = process::activity_warnings(manifest, ctx.processes())?;
    let now = ctx.now();

    let mut result = BackupResult {
        game_slug: manifest.slug.clone(),
        game_name: manifest.name.clone(),
        dry_run: request.dry_run,
        snapshot_id: None,
        snapshot_dir: String::new(),
        source_save_path: source.to_string(),
        files,
        resolved_candidates: candidates.to_vec(),
        metadata: None,
        activity_warnings,
    };

    let store = match (request.dry_run, store) {
        (true, _) => {
            match &request.out_dir {
                Some(out) => result.snapshot_dir = out.clone(),
                None => {
                    let store = ctx.snapshots();
                    let id = store.preview_id(&manifest.slug, now)?;
                    result.snapshot_dir = store.dir(&id, Location::Live).to_string();
                    result.snapshot_id = Some(id.to_string());
                }
            }
            return Ok(result);
        }
        (false, Some(store)) => store,
        (false, None) => bail!("writing a snapshot needs the backup-root lock"),
    };

    let folder = match (&request.folder, &request.out_dir) {
        (Some(folder), None) => Some(crate::folders::ensure(store, &manifest.slug, folder)?),
        (Some(folder), Some(_)) => Some(crate::folders::normalize_name(folder)?),
        (None, _) => None,
    };
    let metadata = SnapshotMetadata {
        format_version: FORMAT_VERSION,
        game_slug: manifest.slug.clone(),
        game_name: manifest.name.clone(),
        created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        kind: request.kind,
        label: request
            .label
            .clone()
            .filter(|label| !label.trim().is_empty()),
        notes: request
            .notes
            .clone()
            .filter(|notes| !notes.trim().is_empty()),
        folder,
        steam_id64: selected.steam_id64.clone(),
        source_path: source.to_string(),
        files: result.files.clone(),
        // Filled in once the payload is written.
        archive_sha256: String::new(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let (dir, metadata) = match &request.out_dir {
        // A loose snapshot: same format, outside the store.
        Some(out) => {
            let dir = prepare_out_dir(Utf8Path::new(out))?;
            let metadata = snapshot::write(&dir, &contents, metadata)?;
            (dir, metadata)
        }
        None => {
            let (id, dir, metadata) = store.create(&manifest.slug, now, &contents, metadata)?;
            result.snapshot_id = Some(id.to_string());
            (dir, metadata)
        }
    };
    result.snapshot_dir = dir.to_string();
    result.metadata = Some(metadata);
    Ok(result)
}

pub(crate) fn ensure_installed(game: &Game<'_>) -> anyhow::Result<()> {
    if !game.installed() {
        bail!(
            "'{}' (Steam app {}) is not installed in any detected Steam library",
            game.manifest.name,
            game.manifest.steam_appid().unwrap_or_default()
        );
    }
    Ok(())
}

/// Paths (relative, `/`-separated, sorted) of the files under `dir` whose
/// name matches one of `patterns`. Restore's temporary files are skipped.
pub(crate) fn list_save_files(dir: &Utf8Path, patterns: &[String]) -> anyhow::Result<Vec<String>> {
    let patterns = compile_patterns(patterns);
    let mut files = Vec::new();
    for entry in WalkDir::new(dir).follow_links(false).sort_by_file_name() {
        let entry = entry.with_context(|| format!("failed to scan {dir}"))?;
        let name = entry.file_name().to_string_lossy();
        if !entry.file_type().is_file()
            || name.starts_with(TEMP_PREFIX)
            || !matches_any(&patterns, &name)
        {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(dir)?
            .to_str()
            .context("save file path is not valid UTF-8")?
            .replace('\\', "/");
        files.push(relative);
    }
    Ok(files)
}

pub(crate) fn compile_patterns(patterns: &[String]) -> Vec<Pattern> {
    patterns
        .iter()
        .filter_map(|pattern| Pattern::new(pattern).ok())
        .collect()
}

pub(crate) fn matches_any(patterns: &[Pattern], file_name: &str) -> bool {
    patterns.iter().any(|pattern| pattern.matches(file_name))
}

fn prepare_out_dir(dir: &Utf8Path) -> anyhow::Result<Utf8PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {dir}"))?;
    if dir.join(snapshot::METADATA_FILE).exists() || dir.join(PAYLOAD_FILE).exists() {
        bail!("{dir} already contains a snapshot");
    }
    Ok(dir.to_path_buf())
}
