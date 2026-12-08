//! Detects whether a game is running by matching process names against the
//! manifest's executable hints.
//!
//! Under Proton, `/proc/<pid>/exe` points at Wine's `wine64-preloader`, not at
//! the game, so the executable link alone never matches. The game's name is
//! in `argv[0]` (as a Windows path, e.g. `S:\...\Game\eldenring.exe`) and in
//! `comm` (cut to 15 bytes by the kernel). Every name a process exposes is
//! checked.

use crate::{GameManifest, types::*};

/// Names a running process is known by. Each is a bare file name, not a path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Basename of `argv[0]`.
    pub argv0_name: Option<String>,
    /// Basename of the executable image.
    pub exe_name: Option<String>,
    /// Linux `comm` (at most 15 bytes).
    pub comm: Option<String>,
    /// Full path of the game: the executable image on Windows, `argv[0]` on
    /// Linux (a Windows path under Proton).
    pub path: Option<String>,
}

impl ProcessInfo {
    /// The most descriptive name, for display.
    pub fn display_name(&self) -> String {
        self.argv0_name
            .clone()
            .or_else(|| self.exe_name.clone())
            .or_else(|| self.comm.clone())
            .unwrap_or_else(|| format!("pid {}", self.pid))
    }

    /// Whether this process is the one `hint` names. A bare file name
    /// matches any of the process's names. A hint with folders, such as
    /// `Dark Souls II/Game/DarkSoulsII.exe`, tells apart games that share an
    /// executable name: it must match the end of the process's full path,
    /// compared folder by folder (either slash, any case). Without a known
    /// path it falls back to the file name.
    pub fn matches(&self, hint: &str) -> bool {
        if hint.contains(['/', '\\'])
            && let Some(path) = self
                .path
                .as_deref()
                .filter(|path| path.contains(['/', '\\']))
        {
            return path_ends_with(path, hint);
        }
        let hint = basename(hint);
        let equal = |name: &Option<String>| {
            name.as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(hint))
        };
        if equal(&self.argv0_name) || equal(&self.exe_name) || equal(&self.comm) {
            return true;
        }
        // comm is truncated to 15 bytes; compare prefixes for longer names.
        self.comm.as_deref().is_some_and(|comm| {
            comm.len() == COMM_MAX_LEN
                && hint.len() > COMM_MAX_LEN
                && hint.is_char_boundary(COMM_MAX_LEN)
                && hint[..COMM_MAX_LEN].eq_ignore_ascii_case(comm)
        })
    }
}

const COMM_MAX_LEN: usize = 15;

pub trait ProcessProvider: Send + Sync {
    fn running_processes(&self) -> anyhow::Result<Vec<ProcessInfo>>;
}

/// Reads the real process table (`/proc` on Linux, the OS process list on
/// Windows).
#[derive(Debug, Clone, Default)]
pub struct PlatformProcessProvider;

impl ProcessProvider for PlatformProcessProvider {
    fn running_processes(&self) -> anyhow::Result<Vec<ProcessInfo>> {
        platform::running_processes()
    }
}

pub fn check_game_activity(
    manifests: &[GameManifest],
    game_slug: Option<&str>,
    provider: &dyn ProcessProvider,
) -> anyhow::Result<CheckGameActivityResult> {
    let processes = provider.running_processes()?;
    let games = manifests
        .iter()
        .filter(|manifest| game_slug.is_none_or(|slug| slug == manifest.slug))
        .map(|manifest| game_activity_from_processes(manifest, &processes))
        .collect();
    Ok(CheckGameActivityResult { games })
}

pub fn activity_warnings(
    manifest: &GameManifest,
    provider: &dyn ProcessProvider,
) -> anyhow::Result<Vec<ActivityWarning>> {
    let processes = provider.running_processes()?;
    Ok(game_activity_from_processes(manifest, &processes).warnings)
}

pub fn game_activity_from_processes(
    manifest: &GameManifest,
    processes: &[ProcessInfo],
) -> GameActivity {
    let hints = manifest
        .ids
        .as_ref()
        .map(|ids| ids.proc.clone())
        .unwrap_or_default();
    let running_processes = processes
        .iter()
        .filter(|process| hints.iter().any(|hint| process.matches(hint)))
        .map(|process| RunningProcess {
            pid: process.pid,
            executable: process.display_name(),
        })
        .collect::<Vec<_>>();
    let warnings = if running_processes.is_empty() {
        Vec::new()
    } else {
        vec![ActivityWarning::GameAppearsRunning {
            processes: running_processes.clone(),
        }]
    };

    GameActivity {
        game_slug: manifest.slug.clone(),
        game_name: manifest.name.clone(),
        process_hints: hints,
        running_processes,
        warnings,
    }
}

fn path_ends_with(path: &str, hint: &str) -> bool {
    let parts = |text: &str| {
        text.split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let (path, hint) = (parts(path), parts(hint));
    !hint.is_empty() && path.ends_with(&hint)
}

fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn non_empty(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{ProcessInfo, basename, non_empty};
    use std::{fs, path::Path};

    pub fn running_processes() -> anyhow::Result<Vec<ProcessInfo>> {
        Ok(from_proc_root(Path::new("/proc")))
    }

    pub(super) fn from_proc_root(root: &Path) -> Vec<ProcessInfo> {
        let Ok(entries) = fs::read_dir(root) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
                from_proc_dir(pid, &entry.path())
            })
            .collect()
    }

    fn from_proc_dir(pid: u32, dir: &Path) -> Option<ProcessInfo> {
        let argv0 = fs::read(dir.join("cmdline")).ok().and_then(|bytes| {
            let argv0 = bytes.split(|byte| *byte == 0).next()?;
            non_empty(&String::from_utf8_lossy(argv0))
        });
        let argv0_name = argv0.as_deref().map(basename).and_then(non_empty);
        let exe_name = fs::read_link(dir.join("exe")).ok().and_then(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(non_empty)
        });
        let comm = fs::read_to_string(dir.join("comm"))
            .ok()
            .and_then(|comm| non_empty(&comm));
        let info = ProcessInfo {
            pid,
            argv0_name,
            exe_name,
            comm,
            path: argv0,
        };
        (info.argv0_name.is_some() || info.exe_name.is_some() || info.comm.is_some())
            .then_some(info)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{ProcessInfo, basename, non_empty};
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    pub fn running_processes() -> anyhow::Result<Vec<ProcessInfo>> {
        let mut system = System::new()
            .map_err(|error| anyhow::anyhow!("failed to read the process list: {error}"))?;
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        Ok(system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessInfo {
                pid: pid.as_u32(),
                argv0_name: None,
                exe_name: process
                    .exe()
                    .and_then(|path| path.file_name())
                    .and_then(|name| name.to_str())
                    .and_then(non_empty),
                comm: process.name().to_str().map(basename).and_then(non_empty),
                path: process
                    .exe()
                    .and_then(|path| path.to_str())
                    .and_then(non_empty),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(hints: &[&str]) -> GameManifest {
        let mut manifest = crate::test_support::manifest("ds3");
        manifest.ids.as_mut().unwrap().proc = hints.iter().map(|hint| hint.to_string()).collect();
        manifest
    }

    fn named(pid: u32, exe: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            exe_name: Some(exe.into()),
            ..Default::default()
        }
    }

    #[test]
    fn native_exe_name_matches_case_insensitively() {
        let activity = game_activity_from_processes(
            &manifest(&["DarkSoulsIII.exe"]),
            &[named(42, "darksoulsiii.exe")],
        );
        assert_eq!(activity.running_processes.len(), 1);
        assert_eq!(activity.warnings.len(), 1);
    }

    #[test]
    fn unrelated_process_does_not_match() {
        let activity = game_activity_from_processes(
            &manifest(&["DarkSoulsIII.exe"]),
            &[named(7, "other.exe")],
        );
        assert!(activity.warnings.is_empty());
    }

    #[test]
    fn any_of_several_hints_matches() {
        let activity = game_activity_from_processes(
            &manifest(&["first.exe", "second.exe"]),
            &[named(9, "second.exe")],
        );
        assert_eq!(activity.running_processes[0].pid, 9);
    }

    /// Shape observed for Elden Ring under Proton Experimental (Phase 0).
    #[test]
    fn proton_game_matches_on_argv0_and_comm_not_exe() {
        let process = ProcessInfo {
            pid: 4693,
            argv0_name: Some(basename(r"S:\steamapps\common\ELDEN RING\Game\eldenring.exe").into()),
            exe_name: Some("wine64-preloader".into()),
            comm: Some("eldenring.exe".into()),
            path: Some(r"S:\steamapps\common\ELDEN RING\Game\eldenring.exe".into()),
        };
        assert!(process.matches("eldenring.exe"));
        assert_eq!(process.display_name(), "eldenring.exe");

        let comm_only = ProcessInfo {
            comm: Some("eldenring.exe".into()),
            exe_name: Some("wine64-preloader".into()),
            ..process
        };
        assert!(comm_only.matches("eldenring.exe"));
    }

    #[test]
    fn truncated_comm_matches_long_names_by_prefix() {
        let process = ProcessInfo {
            pid: 1,
            comm: Some("DarkSoulsRemast".into()),
            ..Default::default()
        };
        assert!(process.matches("DarkSoulsRemastered.exe"));
        assert!(!process.matches("DarkSoulsRemix_Launcher.exe"));
        let short = ProcessInfo {
            pid: 1,
            comm: Some("DarkSoulsII".into()),
            ..Default::default()
        };
        assert!(!short.matches("DarkSoulsIII.exe"));
    }

    #[test]
    fn launcher_wrappers_do_not_match() {
        // The Proton wrapper processes carry the game path deep in argv, but
        // only argv[0] is considered.
        let wrapper = ProcessInfo {
            pid: 4596,
            argv0_name: Some("python3".into()),
            exe_name: Some("python3.13".into()),
            comm: Some("python3".into()),
            path: Some("/usr/bin/python3".into()),
        };
        assert!(!wrapper.matches("eldenring.exe"));
    }

    #[test]
    fn hints_with_paths_fall_back_to_basename_without_a_path() {
        assert!(named(1, "eldenring.exe").matches(r"C:\Games\ELDEN RING\Game\eldenring.exe"));
    }

    /// Dark Souls II and Scholar of the First Sin both run `DarkSoulsII.exe`.
    #[test]
    fn hints_with_folders_tell_apart_games_sharing_an_exe_name() {
        let at = |path: &str| ProcessInfo {
            pid: 1,
            exe_name: Some("DarkSoulsII.exe".into()),
            path: Some(path.into()),
            ..Default::default()
        };
        let vanilla_hint = "Dark Souls II/Game/DarkSoulsII.exe";
        let sotfs_hint = "Dark Souls II Scholar of the First Sin/Game/DarkSoulsII.exe";

        let windows = at(r"D:\SteamLibrary\steamapps\common\Dark Souls II\Game\DarkSoulsII.exe");
        assert!(windows.matches(vanilla_hint));
        assert!(!windows.matches(sotfs_hint));

        let proton = at(
            r"Z:\home\me\.steam\steam\steamapps\common\dark souls ii scholar of the first sin\Game\DarkSoulsII.exe",
        );
        assert!(proton.matches(sotfs_hint));
        assert!(!proton.matches(vanilla_hint));
        // A bare name still matches either.
        assert!(proton.matches("DarkSoulsII.exe"));
    }

    #[test]
    fn check_filters_by_slug() {
        let manifests = vec![
            manifest(&["DarkSoulsIII.exe"]),
            crate::test_support::manifest("other"),
        ];
        let provider = crate::test_support::FakeProcesses(vec![named(1, "DarkSoulsIII.exe")]);

        let result = check_game_activity(&manifests, Some("ds3"), &provider).unwrap();

        assert_eq!(result.games.len(), 1);
        assert_eq!(result.games[0].warnings.len(), 1);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn proc_reader_reads_argv0_and_skips_malformed_entries() {
        let root = crate::test_support::temp_dir();
        std::fs::create_dir_all(root.join("not-a-pid")).unwrap();
        std::fs::create_dir_all(root.join("123")).unwrap();
        std::fs::create_dir_all(root.join("456")).unwrap();
        std::fs::write(
            root.join("456/cmdline"),
            b"S:\\Game\\eldenring.exe\0--flag\0",
        )
        .unwrap();
        std::fs::write(root.join("456/comm"), b"eldenring.exe\n").unwrap();

        let processes = platform::from_proc_root(root.as_std_path());

        assert_eq!(processes.len(), 1);
        assert_eq!(processes[0].pid, 456);
        assert_eq!(processes[0].argv0_name.as_deref(), Some("eldenring.exe"));
        assert_eq!(processes[0].comm.as_deref(), Some("eldenring.exe"));
    }
}
