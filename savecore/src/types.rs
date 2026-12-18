//! Request and response types for [`crate::api`]. These are serialized as
//! the CLI's `--json` output; the on-disk snapshot format lives in
//! [`crate::snapshot`] and is versioned separately.

use crate::{
    config::Retention,
    snapshot::{SnapshotFile, SnapshotKind, SnapshotMetadata},
};
use serde::{Deserialize, Serialize};

// ---- detect ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectGamesResult {
    pub games: Vec<DetectGame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectGame {
    pub name: String,
    pub slug: String,
    pub steam_appid: Option<u32>,
    pub installed_name: Option<String>,
    pub install_dir: Option<String>,
    pub save_candidates: Vec<ResolvedSaveCandidate>,
    pub activity_warnings: Vec<ActivityWarning>,
    /// Characters can be moved between this game's saves.
    #[serde(default)]
    pub characters: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedSaveCandidate {
    pub path: String,
    pub source_template: String,
    pub steam_id64: Option<String>,
    pub exists: bool,
    pub matched_patterns: Vec<String>,
}

// ---- backup ----

#[derive(Debug, Clone, Default)]
pub struct BackupRequest {
    pub game_slug: String,
    /// Pick the save directory for this Steam account when several exist.
    pub steam_id64: Option<String>,
    pub kind: SnapshotKind,
    pub label: Option<String>,
    pub notes: Option<String>,
    /// File the snapshot in this folder (created if needed).
    pub folder: Option<String>,
    /// Optional free-text in-game location (trimmed; empty is ignored).
    pub location: Option<String>,
    /// Write the snapshot into this directory instead of the backup root.
    pub out_dir: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupResult {
    pub game_slug: String,
    pub game_name: String,
    pub dry_run: bool,
    /// `<game>/<timestamp>` for snapshots in the backup root; `None` for
    /// snapshots written elsewhere with `out_dir`.
    pub snapshot_id: Option<String>,
    pub snapshot_dir: String,
    pub source_save_path: String,
    pub files: Vec<SnapshotFile>,
    pub resolved_candidates: Vec<ResolvedSaveCandidate>,
    /// The written metadata; `None` for a dry run.
    pub metadata: Option<SnapshotMetadata>,
    pub activity_warnings: Vec<ActivityWarning>,
}

impl BackupResult {
    /// How to name the snapshot: its snapshot ID, or the directory of a
    /// loose snapshot.
    pub fn display_id(&self) -> &str {
        self.snapshot_id.as_deref().unwrap_or(&self.snapshot_dir)
    }
}

// ---- restore ----

#[derive(Debug, Clone, Default)]
pub struct RestoreRequest {
    pub game_slug: String,
    /// A snapshot ID (`<game>/<timestamp>`) or a path to a snapshot directory.
    pub snapshot: String,
    pub steam_id64: Option<String>,
    /// Restore even though the game appears to be running. Only useful at
    /// the title screen: FromSoft games read the save there and overwrite it
    /// from memory once a character is loaded. Quickload sets this.
    pub allow_while_running: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestorePlanResult {
    pub target_game_slug: String,
    pub snapshot: SnapshotSummary,
    pub restore_destination_path: Option<String>,
    pub target_exists: bool,
    /// Save files the restore writes. Files in the destination that aren't
    /// listed are left untouched.
    pub files_to_restore: Vec<RestoreFile>,
    /// Archive entries that don't match the game's save patterns; never
    /// written.
    pub skipped_files: Vec<String>,
    /// Whether the current save files are backed up first (they are whenever
    /// a restore would overwrite something).
    pub safety_backup_planned: bool,
    pub resolved_candidates: Vec<ResolvedSaveCandidate>,
    pub warnings: Vec<RestorePlanWarning>,
    pub blocking_warnings: Vec<RestorePlanWarning>,
    pub activity_warnings: Vec<ActivityWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreFile {
    pub path: String,
    pub size: u64,
    pub action: RestoreAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreAction {
    Create,
    Overwrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestorePlanWarning {
    GameNotCurrentlyDetected,
    NoRestoreTargetResolved,
    SaveDirMissing,
    SnapshotAppearsIncompatible,
    SnapshotIntegrityMismatch,
    MultipleCandidateTargets,
    AmbiguousSteamId,
    /// The snapshot was taken from another Steam account's save directory.
    SteamIdMismatch,
    /// The destination has `steam_autocloud.vdf`: Steam Cloud syncs it.
    SteamCloudMayOverwrite,
    /// The game is running and the request didn't allow that.
    GameRunning,
    /// The game is running and the request allowed it.
    RestoringWhileRunning,
}

impl RestorePlanWarning {
    pub fn blocks_restore_execution(&self) -> bool {
        !matches!(
            self,
            Self::SaveDirMissing
                | Self::SteamIdMismatch
                | Self::SteamCloudMayOverwrite
                | Self::RestoringWhileRunning
        )
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::GameNotCurrentlyDetected => {
                "the game is not installed in any detected Steam library"
            }
            Self::NoRestoreTargetResolved => "no save directory could be resolved for this game",
            Self::SaveDirMissing => "the save directory doesn't exist yet and will be created",
            Self::SnapshotAppearsIncompatible => {
                "the snapshot belongs to a different game or contains no save files"
            }
            Self::SnapshotIntegrityMismatch => {
                "the snapshot archive doesn't match its recorded checksum"
            }
            Self::MultipleCandidateTargets => "several save directories exist for this game",
            Self::AmbiguousSteamId => {
                "pass a Steam ID to choose which account's save directory to restore into"
            }
            Self::SteamIdMismatch => {
                "the snapshot was taken from a different Steam account than the one being \
                 restored into; the game may refuse to load a save that belongs to another account"
            }
            Self::SteamCloudMayOverwrite => {
                "Steam Cloud syncs this save directory and may overwrite the restored save; \
                 restore while the game is at the title screen (or closed), and if Steam reports \
                 a cloud conflict on next launch, keep the local files"
            }
            Self::GameRunning => {
                "the game is running; quit to the title screen and use quickload, or close the game first"
            }
            Self::RestoringWhileRunning => {
                "the game is running: be at the title screen and load the character only after the restore, or the game will overwrite it"
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreResult {
    pub dry_run: bool,
    pub plan: RestorePlanResult,
    pub safety_backup: Option<BackupResult>,
    /// Set when no safety snapshot was needed because the current save files
    /// already match this snapshot.
    pub current_save_matches: Option<String>,
    /// Safety snapshots removed by retention afterwards.
    pub pruned: Vec<String>,
}

// ---- activity ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckGameActivityResult {
    pub games: Vec<GameActivity>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameActivity {
    pub game_slug: String,
    pub game_name: String,
    pub process_hints: Vec<String>,
    pub running_processes: Vec<RunningProcess>,
    pub warnings: Vec<ActivityWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningProcess {
    pub pid: u32,
    pub executable: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityWarning {
    GameAppearsRunning { processes: Vec<RunningProcess> },
}

// ---- snapshots ----

/// Which of a game's snapshots to list, by folder or location.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SnapshotFilter {
    #[default]
    All,
    /// Snapshots in no folder.
    Unfiled,
    /// Snapshots in this folder; names compare ignoring letter case, as
    /// folder names do everywhere.
    Folder(String),
    /// Snapshots at this location across all folders; names compare ignoring
    /// letter case and surrounding spaces.
    Location(String),
}

impl SnapshotFilter {
    pub fn matches(&self, snapshot: &SnapshotSummary) -> bool {
        match self {
            Self::All => true,
            Self::Unfiled => snapshot.folder.is_none(),
            Self::Folder(name) => snapshot
                .folder
                .as_deref()
                .is_some_and(|folder| crate::folders::same_name(folder, name)),
            Self::Location(name) => {
                !name.trim().is_empty()
                    && snapshot
                        .location
                        .as_deref()
                        .is_some_and(|location| crate::locations::same_name(location, name))
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListSnapshotsResult {
    pub backup_root: String,
    pub snapshots: Vec<SnapshotSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShowSnapshotResult {
    pub snapshot: SnapshotSummary,
    pub metadata: Option<SnapshotMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSummary {
    /// `<game>/<timestamp>` inside the backup root, otherwise the directory path.
    pub id: String,
    pub dir: String,
    pub game_slug: String,
    pub created_at: Option<String>,
    pub kind: Option<SnapshotKind>,
    pub label: Option<String>,
    /// The folder the snapshot is filed in.
    #[serde(default)]
    pub folder: Option<String>,
    /// The free-text in-game location of the snapshot.
    #[serde(default)]
    pub location: Option<String>,
    /// How many times this snapshot has been quickloaded.
    #[serde(default)]
    pub attempts: u32,
    pub steam_id64: Option<String>,
    pub file_count: Option<usize>,
    pub archive_size: Option<u64>,
    pub integrity: SnapshotIntegrity,
    pub warnings: Vec<SnapshotWarning>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotIntegrity {
    /// The archive's checksum matches the metadata.
    Verified,
    Mismatch,
    /// Not checked (listing skips hashing to stay fast).
    Unchecked,
    /// Can't be checked: metadata or archive is missing or unreadable.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotWarning {
    MissingMetadata,
    InvalidMetadata,
    UnsupportedFormatVersion,
    MissingArchive,
}

// ---- settings ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectiveSettingsResult {
    pub config_path: Option<String>,
    pub config_loaded: bool,
    pub backup_root: String,
    pub steam_root_override: Option<String>,
    /// Where the game manifest override file is looked for.
    pub manifests_path: Option<String>,
    /// Whether that file exists and was applied.
    pub manifests_loaded: bool,
    pub retention: Retention,
}

// ---- quick slots ----

#[derive(Debug, Clone, Default)]
pub struct QuickRequest {
    pub game_slug: String,
    /// Quicksave: which account's save directory to copy when several exist.
    /// Quickload: where to restore; defaults to the account the quicksave
    /// was taken from.
    pub steam_id64: Option<String>,
    /// Quickload: when the game is running with a character loaded, quit it
    /// to the title screen first (instant quitout, for the games that
    /// support it) and wait for the save it writes on the way out.
    pub quit_out_first: bool,
}

impl QuickRequest {
    pub fn new(game_slug: impl Into<String>) -> Self {
        Self {
            game_slug: game_slug.into(),
            steam_id64: None,
            quit_out_first: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuicksaveResult {
    pub backup: BackupResult,
    /// Older quicksaves removed by retention.
    pub pruned: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickloadResult {
    /// The quick slot snapshot that was restored.
    pub snapshot_id: String,
    /// The snapshot's attempt count after this quickload.
    #[serde(default)]
    pub attempts: u32,
    /// Whether the game was quit to the title screen first
    /// ([`QuickRequest::quit_out_first`]).
    #[serde(default)]
    pub quit_out: bool,
    pub restore: RestoreResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuitoutResult {
    pub game_slug: String,
    /// False when no character was loaded (the title screen, or loading),
    /// so there was nothing to quit.
    pub quit_out: bool,
}

/// Which snapshot quickload restores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickSelection {
    /// A specific snapshot of the game (ID or directory in the backup root),
    /// of any kind.
    Snapshot(String),
    /// The quicksave before the current one.
    Older,
    /// The quicksave after the current one.
    Newer,
    /// The newest quicksave.
    Newest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSlotsResult {
    pub game_slug: String,
    /// What quickload restores: the selected snapshot, otherwise the newest
    /// quicksave.
    pub current: Option<String>,
    /// Why the quick slot couldn't be read. When set, `current` is `None`
    /// even if quicksaves are available.
    pub problem: Option<String>,
    /// The game's quicksaves, newest first.
    pub quicksaves: Vec<SnapshotSummary>,
}

// ---- auto-backup ----

#[derive(Debug, Clone, Default)]
pub struct AutoBackupRequest {
    pub game_slug: String,
    pub steam_id64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoBackupResult {
    /// The new snapshot; `None` when the save files already match one.
    pub snapshot: Option<BackupResult>,
    /// The existing snapshot holding exactly the current save files.
    pub unchanged_since: Option<String>,
    /// Older auto snapshots removed by retention.
    pub pruned: Vec<String>,
}

// ---- retention ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PruneResult {
    pub dry_run: bool,
    pub retention: Retention,
    /// Snapshots removed (or, for a dry run, that would be).
    pub removed: Vec<SnapshotSummary>,
    /// Trashed snapshots deleted for good because they were older than
    /// `trash_days` (never on a dry run).
    #[serde(default)]
    pub purged_trash: Vec<String>,
}

/// A deleted snapshot waiting in the trash.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashEntry {
    /// `id` is `<game>/<timestamp>`, as before it was deleted.
    pub summary: SnapshotSummary,
    /// RFC 3339; missing if the trash record is unreadable.
    pub trashed_at: Option<String>,
    /// When it will be deleted for good; `None` if never.
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListTrashResult {
    pub backup_root: String,
    pub trash_days: u32,
    pub entries: Vec<TrashEntry>,
}

/// Trashed snapshots deleted for good, or for a dry run, that would be.
///
/// Serializes as `{"dry_run":true,"would_delete":[..]}` or
/// `{"deleted":[..],"dry_run":false}`: the CLI's JSON, which predates this
/// type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyTrashResult {
    pub dry_run: bool,
    /// Snapshot IDs, most recently trashed first.
    pub ids: Vec<String>,
}

impl Serialize for EmptyTrashResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("EmptyTrashResult", 2)?;
        if self.dry_run {
            state.serialize_field("dry_run", &true)?;
            state.serialize_field("would_delete", &self.ids)?;
        } else {
            state.serialize_field("deleted", &self.ids)?;
            state.serialize_field("dry_run", &false)?;
        }
        state.end()
    }
}

/// A folder created or renamed: its name as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderResult {
    pub folder: String,
}

/// A removed folder: how many snapshots it held, which are now unfiled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveFolderResult {
    pub unfiled: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderInfo {
    pub name: String,
    pub snapshot_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListFoldersResult {
    pub game_slug: String,
    /// In the game's order (`folders.json`), then any only snapshots name.
    pub folders: Vec<FolderInfo>,
    pub unfiled_count: usize,
}

/// Everything a snapshot browser shows for one game (see
/// [`crate::api::game_snapshots`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameSnapshotsResult {
    /// Newest first.
    pub snapshots: Vec<SnapshotSummary>,
    pub quick: QuickSlotsResult,
    pub folders: ListFoldersResult,
    /// Most recently deleted first.
    pub trash: Vec<TrashEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationInfo {
    pub name: String,
    pub snapshot_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListLocationsResult {
    pub game_slug: String,
    /// Locations in use on live snapshots, grouped ignoring letter case,
    /// showing the first spelling seen.
    pub locations: Vec<LocationInfo>,
}

/// The snapshots whose location was set or cleared.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetLocationResult {
    /// The normalized location written, or `None` when cleared.
    pub location: Option<String>,
    pub snapshots: Vec<SnapshotSummary>,
}

/// A location renamed across a game's snapshots (live and in the trash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameLocationResult {
    /// The location name as stored after the rename.
    pub location: String,
    /// How many snapshots (live and trashed) were updated.
    pub updated: usize,
}

// ---- characters ----

/// What to read characters from.
#[derive(Debug, Clone, Default)]
pub struct CharactersRequest {
    pub game_slug: String,
    /// A snapshot ID; `None` reads the live save.
    pub snapshot: Option<String>,
    /// Which save file (e.g. `ER0000.co2` for Seamless Co-op); defaults to
    /// the game's main one.
    pub file: Option<String>,
    /// The live save's Steam account, when several exist.
    pub steam_id64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterSlot {
    /// 1 to 10, as the game's load menu counts.
    pub slot: usize,
    /// The load menu lists this slot.
    pub active: bool,
    /// `None` in games whose characters have no names (Sekiro).
    pub name: Option<String>,
    /// `None` in games whose load menu shows no level (Sekiro).
    pub level: Option<u32>,
    pub seconds_played: u32,
    /// Where the character is, when Bonfire knows the game's place names.
    pub place: Option<String>,
    /// The slot's data matches its checksum.
    pub checksum_ok: bool,
}

impl CharacterSlot {
    /// The character as lists show it: its name and level, or, in games
    /// whose characters have neither (Sekiro), where it is and how long
    /// it's been played.
    pub fn label(&self) -> String {
        match (&self.name, self.level) {
            (name, Some(level)) => {
                let name = name.as_deref().unwrap_or("(unnamed)");
                format!("{name}, level {level}")
            }
            (Some(name), None) => name.clone(),
            (None, None) => {
                let (hours, minutes) = (self.seconds_played / 3600, self.seconds_played / 60 % 60);
                let played = format!("{hours} h {minutes:02} min played");
                match &self.place {
                    Some(place) => format!("{place}, {played}"),
                    None => played,
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharactersResult {
    pub game_slug: String,
    /// The snapshot read, or `None` for the live save.
    pub snapshot: Option<String>,
    /// The save directory (live) or snapshot directory read.
    pub location: String,
    /// The character save files available there.
    pub files: Vec<String>,
    /// The file the slots are from.
    pub file: String,
    /// The account the file belongs to, in games whose saves record it
    /// (not Dark Souls Remastered's).
    pub steam_id64: Option<String>,
    pub slots: Vec<CharacterSlot>,
}

/// Copies one character into a slot of the live save.
#[derive(Debug, Clone, Default)]
pub struct CopyCharacterRequest {
    pub game_slug: String,
    /// Copy from this snapshot; `None` copies within the live save.
    pub from_snapshot: Option<String>,
    /// Source file; defaults to the game's main save file.
    pub from_file: Option<String>,
    /// 1 to 10.
    pub from_slot: usize,
    /// Live save file to write; defaults to the source file's name.
    pub to_file: Option<String>,
    /// 1 to 10.
    pub to_slot: usize,
    /// The live save's Steam account, when several exist.
    pub steam_id64: Option<String>,
    /// Allow replacing a character already in `to_slot`.
    pub replace: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyCharacterResult {
    pub game_slug: String,
    pub save_dir: String,
    pub file: String,
    pub from_slot: usize,
    pub to_slot: usize,
    pub name: Option<String>,
    /// The character that was replaced, if the slot was in use.
    pub replaced: Option<String>,
    /// SteamID64s (decimal) the character was moved from and to, when the
    /// source belongs to another account.
    pub steam_id_changed: Option<(String, String)>,
    /// The snapshot keeping the save as it was before, unless an identical
    /// snapshot already existed (then `current_save_matches` names it).
    pub safety_backup: Option<String>,
    pub current_save_matches: Option<String>,
    pub pruned: Vec<String>,
}
