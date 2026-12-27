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
    /// Basename of the executable image.
    pub exe_name: Option<String>,
    /// Linux `comm` (at most 15 bytes), or the image name on Windows.
    pub comm: Option<String>,
    /// Full path of the game: `argv[0]` on Linux (a Windows path under
    /// Proton). `None` on Windows, where [`Self::matches`] reads it if needed.
    pub path: Option<String>,
}

impl ProcessInfo {
    /// The file names this process goes by, the most descriptive first.
    fn names(&self) -> impl Iterator<Item = &str> {
        let path_name = self.path.as_deref().map(basename);
        [path_name, self.exe_name.as_deref(), self.comm.as_deref()]
            .into_iter()
            .flatten()
            .filter(|name| !name.is_empty())
    }

    /// The most descriptive name, for display.
    pub fn display_name(&self) -> String {
        self.names()
            .next()
            .map_or_else(|| format!("pid {}", self.pid), str::to_string)
    }

    /// Whether this process is the one `hint` names. A bare file name
    /// matches any of the process's names. A hint with folders, such as
    /// `Dark Souls II/Game/DarkSoulsII.exe`, tells apart games that share an
    /// executable name: it must match the end of the process's full path,
    /// compared folder by folder (either slash, any case). Without a known
    /// path it falls back to the file name.
    pub fn matches(&self, hint: &str) -> bool {
        let hint = hint.trim_end_matches(['/', '\\']);
        if !self.has_name(basename(hint)) {
            return false;
        }
        if !hint.contains(['/', '\\']) {
            return true;
        }
        self.path
            .clone()
            .or_else(|| platform::image_path(self.pid))
            .filter(|path| path.contains(['/', '\\']))
            .is_none_or(|path| path_ends_with(&path, hint))
    }

    fn has_name(&self, wanted: &str) -> bool {
        // Any case, as in `path_ends_with`: names needn't be ASCII.
        let same = |name: &str| {
            name.eq_ignore_ascii_case(wanted)
                || (!wanted.is_ascii() && name.to_lowercase() == wanted.to_lowercase())
        };
        if self.names().any(same) {
            return true;
        }
        // comm is truncated to 15 bytes; compare prefixes for longer names.
        self.comm.as_deref().is_some_and(|comm| {
            comm.len() == COMM_MAX_LEN
                && wanted.len() > COMM_MAX_LEN
                && wanted.is_char_boundary(COMM_MAX_LEN)
                && wanted[..COMM_MAX_LEN].eq_ignore_ascii_case(comm)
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

pub(crate) fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn non_empty(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{ProcessInfo, non_empty};
    use anyhow::{Context as _, ensure};
    use std::{fs, path::Path};

    pub fn running_processes() -> anyhow::Result<Vec<ProcessInfo>> {
        from_proc_root(Path::new("/proc"))
            .context("failed to read the list of running programs from /proc")
    }

    /// `argv[0]` is read with the list.
    pub(super) fn image_path(_pid: u32) -> Option<String> {
        None
    }

    /// Skips a process that exits or can't be read, but fails when the list
    /// itself can't be read to its end.
    pub(super) fn from_proc_root(root: &Path) -> anyhow::Result<Vec<ProcessInfo>> {
        let mut processes = Vec::new();
        for entry in fs::read_dir(root)? {
            // An error here ends the list early; it isn't about one process.
            let entry = entry?;
            let pid = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok());
            processes.extend(pid.and_then(|pid| from_proc_dir(pid, &entry.path())));
        }
        // A mounted /proc lists at least this process, even with `hidepid`.
        ensure!(!processes.is_empty(), "it is empty; is it mounted?");
        Ok(processes)
    }

    fn from_proc_dir(pid: u32, dir: &Path) -> Option<ProcessInfo> {
        let argv0 = fs::read(dir.join("cmdline")).ok().and_then(|bytes| {
            let argv0 = bytes.split(|byte| *byte == 0).next()?;
            non_empty(&String::from_utf8_lossy(argv0))
        });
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
            exe_name,
            comm,
            path: argv0,
        };
        let named = info.names().next().is_some();
        named.then_some(info)
    }
}

/// One `NtQuerySystemInformation` call lists every process with its image
/// name without opening any of them; the Toolhelp snapshot reads the same
/// list and takes longer. Only the full path needs a process opened, so it's
/// read for a process whose name already matches.
#[cfg(target_os = "windows")]
mod platform {
    use super::{ProcessInfo, non_empty};
    use anyhow::bail;
    use std::{
        mem::{size_of, size_of_val},
        ptr,
    };
    use windows_sys::{
        Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation},
        Win32::{
            Foundation::{
                CloseHandle, STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
            },
            System::{
                Threading::{
                    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
                },
                WindowsProgramming::SYSTEM_PROCESS_INFORMATION,
            },
        },
    };

    pub fn running_processes() -> anyhow::Result<Vec<ProcessInfo>> {
        // About 1 MB is used with 400 processes and their threads. A call
        // that's too small costs as much as one that fits. `u64` for its
        // alignment.
        let mut list = vec![0; 2 * 1024 * 1024 / 8];
        let len = query(&mut list)?;
        parse(&as_bytes(&list)[..len])
    }

    pub(super) fn as_bytes(list: &[u64]) -> &[u8] {
        // SAFETY: the bytes are those of `list`, borrowed as long as it is;
        // any bytes are valid `u8`s.
        unsafe { std::slice::from_raw_parts(list.as_ptr().cast(), size_of_val(list)) }
    }

    /// Fills `list` with the process list and returns its length in bytes.
    pub(super) fn query(list: &mut Vec<u64>) -> anyhow::Result<usize> {
        // Processes start between calls, so the size asked for can be too
        // small by the next one.
        for _ in 0..8 {
            let capacity = list.len() * size_of::<u64>();
            let mut needed = 0u32;
            // SAFETY: `list` is valid for `capacity` bytes, and `needed` for a
            // u32.
            let status = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    list.as_mut_ptr().cast(),
                    u32::try_from(capacity).unwrap_or(u32::MAX),
                    &mut needed,
                )
            };
            if status >= 0 {
                return Ok((needed as usize).min(capacity));
            }
            if status != STATUS_INFO_LENGTH_MISMATCH && status != STATUS_BUFFER_TOO_SMALL {
                bail!("failed to read the process list: NTSTATUS {status:#010x}");
            }
            let bytes = (needed as usize).max(capacity) + capacity / 4;
            list.resize(bytes.div_ceil(size_of::<u64>()), 0);
        }
        bail!("failed to read the process list: it kept growing")
    }

    /// Reads the entries of a `SystemProcessInformation` list. Offsets and
    /// name pointers are checked against `bytes`.
    pub(super) fn parse(bytes: &[u8]) -> anyhow::Result<Vec<ProcessInfo>> {
        let mut entries = Vec::new();
        let mut offset = 0usize;
        loop {
            if offset
                .checked_add(size_of::<SYSTEM_PROCESS_INFORMATION>())
                .is_none_or(|end| end > bytes.len())
            {
                bail!("failed to read the process list: an entry runs past its end");
            }
            // SAFETY: the struct's bytes are in `bytes` (checked above); it's
            // plain data, and the read doesn't need alignment.
            let info = unsafe {
                ptr::read_unaligned(
                    bytes
                        .as_ptr()
                        .add(offset)
                        .cast::<SYSTEM_PROCESS_INFORMATION>(),
                )
            };
            entries.push(ProcessInfo {
                pid: info.UniqueProcessId as usize as u32,
                comm: image_name(bytes, &info.ImageName)?,
                ..Default::default()
            });
            if info.NextEntryOffset == 0 {
                return Ok(entries);
            }
            offset = offset.saturating_add(info.NextEntryOffset as usize);
        }
    }

    /// The name an entry points to, which is inside the list.
    fn image_name(bytes: &[u8], name: &UNICODE_STRING) -> anyhow::Result<Option<String>> {
        // The System Idle Process has no name.
        if name.Length == 0 || name.Buffer.is_null() {
            return Ok(None);
        }
        let units = (name.Buffer as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .and_then(|start| bytes.get(start..start.checked_add(name.Length.into())?));
        let Some(units) = units else {
            bail!("failed to read the process list: a name points outside it");
        };
        let units = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_ne_bytes(*pair))
            .collect::<Vec<_>>();
        Ok(Some(String::from_utf16_lossy(&units)))
    }

    /// The full path of `pid`'s executable, or `None` when the process can't
    /// be opened (another user's, or protected) or its path can't be read.
    pub(super) fn image_path(pid: u32) -> Option<String> {
        // The System Idle Process can't be opened.
        if pid == 0 {
            return None;
        }
        // SAFETY: plain call; the handle is closed below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32 * 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: `buffer` is valid for `len` UTF-16 units.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) };
        // SAFETY: the handle came from OpenProcess and is closed once.
        unsafe { CloseHandle(handle) };
        if ok == 0 {
            return None;
        }
        String::from_utf16(&buffer[..len as usize])
            .ok()
            .as_deref()
            .and_then(non_empty)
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
    fn hints_with_paths_fall_back_to_basename_without_a_path() {
        assert!(named(1, "eldenring.exe").matches(r"C:\Games\ELDEN RING\Game\eldenring.exe"));
    }

    #[test]
    fn hints_with_folders_match_accented_names_in_any_case_and_a_trailing_slash() {
        let process = ProcessInfo {
            pid: 1,
            comm: Some("élan.exe".into()),
            path: Some(r"D:\Games\élan\élan.exe".into()),
            ..Default::default()
        };
        assert!(process.matches("Élan/ÉLAN.exe"));
        assert!(process.matches("ÉLAN.exe"));
        assert!(process.matches("élan/élan.exe/"));
        assert!(!process.matches("other/élan.exe"));
        assert!(!process.matches("/"));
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
        let provider = crate::test_support::SharedProcesses::running("DarkSoulsIII.exe");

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

        let processes = platform::from_proc_root(root.as_std_path()).unwrap();

        assert_eq!(processes.len(), 1);
        assert_eq!(processes[0].pid, 456);
        assert!(processes[0].matches("Game/eldenring.exe"));
        assert_eq!(processes[0].display_name(), "eldenring.exe");
        assert_eq!(processes[0].comm.as_deref(), Some("eldenring.exe"));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn proc_reader_fails_without_a_process_list() {
        let root = crate::test_support::temp_dir();
        // An unmounted /proc is an empty folder.
        assert!(platform::from_proc_root(root.as_std_path()).is_err());
        assert!(platform::from_proc_root(root.join("missing").as_std_path()).is_err());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn proc_list_has_this_process() {
        let processes = PlatformProcessProvider.running_processes().unwrap();
        assert!(
            processes
                .iter()
                .any(|process| process.pid == std::process::id())
        );
    }

    /// The real list.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_list_has_this_process_with_its_name_and_path() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let folder = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
        let processes = PlatformProcessProvider.running_processes().unwrap();
        let own = processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .unwrap();
        assert!(own.comm.as_deref().unwrap().eq_ignore_ascii_case(name));
        let path = platform::image_path(own.pid).unwrap();
        let canonical = |path: &std::path::Path| std::fs::canonicalize(path).unwrap();
        assert_eq!(canonical(path.as_ref()), canonical(&exe), "{path}");
        assert!(own.matches(&format!("{folder}/{name}")));
        assert!(!own.matches(&format!("not-{folder}/{name}")));
        assert!(processes.len() > 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_list_grows_when_it_is_too_small() {
        let mut list = vec![0u64; 1024];
        let len = platform::query(&mut list).unwrap();
        assert!(list.len() > 1024);
        let processes = platform::parse(&platform::as_bytes(&list)[..len]).unwrap();
        let own = std::process::id();
        assert!(processes.iter().any(|process| process.pid == own));
    }

    /// Builds a `SystemProcessInformation` list in `list`, as the kernel
    /// does: entries chained by offset, names after them.
    #[cfg(target_os = "windows")]
    fn windows_list(list: &mut [u64], entries: &[(u32, &str)]) {
        use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
        let size = size_of::<SYSTEM_PROCESS_INFORMATION>().next_multiple_of(8);
        let base = list.as_mut_ptr().cast::<u8>();
        let mut names = size * entries.len();
        for (index, (pid, name)) in entries.iter().enumerate() {
            let units = name.encode_utf16().collect::<Vec<_>>();
            // SAFETY: SYSTEM_PROCESS_INFORMATION is plain data; all zeroes is
            // a valid value.
            let mut info: SYSTEM_PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            if index + 1 < entries.len() {
                info.NextEntryOffset = size as u32;
            }
            info.UniqueProcessId = *pid as usize as _;
            info.ImageName.Length = (units.len() * 2) as u16;
            info.ImageName.MaximumLength = info.ImageName.Length;
            assert!(names + units.len() * 2 <= size_of_val(list));
            // SAFETY: both writes are inside `list` (asserted above, and the
            // entries come before the names).
            unsafe {
                if !units.is_empty() {
                    info.ImageName.Buffer = base.add(names).cast();
                    std::ptr::copy_nonoverlapping(
                        units.as_ptr(),
                        info.ImageName.Buffer,
                        units.len(),
                    );
                }
                std::ptr::write_unaligned(base.add(index * size).cast(), info);
            }
            names += units.len() * 2;
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_list_parser_reads_entries_and_rejects_bad_offsets() {
        let mut list = vec![0u64; 256];
        windows_list(&mut list, &[(0, ""), (1234, "DarkSoulsII.exe")]);
        let entries = platform::parse(platform::as_bytes(&list)).unwrap();
        assert_eq!(
            entries,
            [
                ProcessInfo::default(),
                ProcessInfo {
                    pid: 1234,
                    comm: Some("DarkSoulsII.exe".into()),
                    ..Default::default()
                },
            ]
        );

        // Cut off before the second entry ends.
        let entry =
            size_of::<windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION>()
                .next_multiple_of(8);
        assert!(platform::parse(&platform::as_bytes(&list)[..entry + 8]).is_err());
        // Cut off before the second entry's name.
        assert!(platform::parse(&platform::as_bytes(&list)[..2 * entry]).is_err());
        assert!(platform::parse(&[]).is_err());
    }
}
