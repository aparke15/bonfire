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

/// One `NtQuerySystemInformation` call lists every process with its image
/// name and creation time without opening any of them; the Toolhelp snapshot
/// reads the same list. Only the full path needs a process opened, and it
/// can't change while the process runs, so it's read once and kept, keyed by
/// process ID *and* creation time. Windows reuses process IDs quickly, and a
/// reused ID must never inherit an earlier process's path: Dark Souls II and
/// Scholar of the First Sin share an exe name and differ only by path.
#[cfg(target_os = "windows")]
mod platform {
    use super::{ProcessInfo, basename, non_empty};
    use anyhow::bail;
    use std::{
        collections::HashMap,
        mem::{size_of, size_of_val},
        ops::Range,
        ptr,
        sync::{LazyLock, Mutex, PoisonError},
    };
    use windows_sys::{
        Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation},
        Win32::{
            Foundation::{
                CloseHandle, FILETIME, HANDLE, STATUS_BUFFER_TOO_SMALL,
                STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
            },
            System::{
                ProcessStatus::K32GetModuleFileNameExW,
                Threading::{
                    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION,
                    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
                },
                WindowsProgramming::SYSTEM_PROCESS_INFORMATION,
            },
        },
    };

    pub fn running_processes() -> anyhow::Result<Vec<ProcessInfo>> {
        static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::new()));
        // A panic can't leave the state wrong, only out of date: every
        // cached path is checked against the process's creation time.
        STATE.lock().unwrap_or_else(PoisonError::into_inner).poll()
    }

    struct State {
        /// `NtQuerySystemInformation`'s output (about 1 MB with 400
        /// processes and their threads), kept between calls. `u64` for its
        /// alignment.
        list: Vec<u64>,
        /// Room for one path, kept between calls.
        path: Vec<u16>,
        /// Paths read so far: process ID to creation time and path.
        paths: HashMap<u32, (i64, String)>,
        /// This process's creation time from `GetProcessTimes`, to check the
        /// creation times read from the list.
        own_creation_time: Option<i64>,
    }

    impl State {
        fn new() -> Self {
            Self {
                // A call that's too small costs as much as one that fits.
                list: vec![0; 2 * 1024 * 1024 / 8],
                path: vec![0; 32 * 1024],
                paths: HashMap::new(),
                own_creation_time: own_creation_time(),
            }
        }

        fn poll(&mut self) -> anyhow::Result<Vec<ProcessInfo>> {
            let len = query(&mut self.list)?;
            let entries = parse(&as_bytes(&self.list)[..len])?;
            // The creation time sits in a reserved field. Its offset hasn't
            // changed since Windows NT, but if it ever does, every path is
            // read on every call instead of being taken from the cache.
            let own_pid = std::process::id();
            let trusted = self.own_creation_time.is_some_and(|created| {
                entries
                    .iter()
                    .any(|entry| entry.pid == own_pid && entry.created == created)
            });
            Ok(resolve(&entries, &mut self.paths, trusted, |pid| {
                image_path(pid, &mut self.path)
            }))
        }
    }

    /// A process as the list gives it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct Entry {
        pub pid: u32,
        /// Creation time, in 100 ns units since 1601.
        pub created: i64,
        pub name: Option<String>,
    }

    /// Builds the process list from `entries`, calling `read_path` only for
    /// processes not seen before. Only paths that were read are kept, so a
    /// failed read is tried again next time. When `trusted` is false nothing
    /// is kept, and every path is read.
    pub(super) fn resolve(
        entries: &[Entry],
        paths: &mut HashMap<u32, (i64, String)>,
        trusted: bool,
        mut read_path: impl FnMut(u32) -> Option<String>,
    ) -> Vec<ProcessInfo> {
        if !trusted {
            paths.clear();
        }
        let mut kept = HashMap::with_capacity(paths.len());
        let processes = entries
            .iter()
            .map(|entry| {
                let path = match paths.remove(&entry.pid) {
                    Some((created, path)) if created == entry.created => Some(path),
                    _ => read_path(entry.pid),
                };
                if trusted && let Some(path) = &path {
                    kept.insert(entry.pid, (entry.created, path.clone()));
                }
                ProcessInfo {
                    pid: entry.pid,
                    argv0_name: None,
                    exe_name: path.as_deref().map(basename).and_then(non_empty),
                    comm: entry.name.as_deref().map(basename).and_then(non_empty),
                    path,
                }
            })
            .collect();
        *paths = kept;
        processes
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

    /// `Reserved1` holds WorkingSetPrivateSize (8 bytes), HardFaultCount (4),
    /// NumberOfThreadsHighWatermark (4), CycleTime (8), then CreateTime (8).
    const CREATE_TIME: Range<usize> = 24..32;

    /// Reads the entries of a `SystemProcessInformation` list. Offsets and
    /// name pointers are checked against `bytes`.
    pub(super) fn parse(bytes: &[u8]) -> anyhow::Result<Vec<Entry>> {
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
            let created = info.Reserved1[CREATE_TIME]
                .try_into()
                .map(i64::from_ne_bytes)?;
            entries.push(Entry {
                pid: info.UniqueProcessId as usize as u32,
                created,
                name: image_name(bytes, &info.ImageName)?,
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
    /// Asks for full query rights, then limited ones, which elevated
    /// processes allow; the path can be read with either.
    fn image_path(pid: u32, buffer: &mut [u16]) -> Option<String> {
        // The System Idle Process can't be opened.
        if pid == 0 {
            return None;
        }
        let open = |access| {
            // SAFETY: plain call; the handle is closed by the caller.
            let handle = unsafe { OpenProcess(access, 0, pid) };
            (!handle.is_null()).then_some(handle)
        };
        let handle: HANDLE = open(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)
            .or_else(|| open(PROCESS_QUERY_LIMITED_INFORMATION))?;
        let capacity = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: `buffer` is valid for `capacity` UTF-16 units; a null module
        // means the executable.
        let len = unsafe {
            K32GetModuleFileNameExW(handle, ptr::null_mut(), buffer.as_mut_ptr(), capacity)
        } as usize;
        // SAFETY: the handle came from OpenProcess and is closed once.
        unsafe { CloseHandle(handle) };
        // A full buffer means the path was cut short.
        if len == 0 || len >= buffer.len() {
            return None;
        }
        String::from_utf16(&buffer[..len])
            .ok()
            .as_deref()
            .and_then(non_empty)
    }

    /// This process's creation time, in the list's units.
    pub(super) fn own_creation_time() -> Option<i64> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo-handle needs no closing; each pointer is to a
        // FILETIME.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        let time = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        (ok != 0).then_some(time as i64)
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

    /// The real list, read twice so the second answer comes from the cache.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_list_has_this_process_with_its_name_and_path() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let folder = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
        for _ in 0..2 {
            let processes = PlatformProcessProvider.running_processes().unwrap();
            let own = processes
                .iter()
                .find(|process| process.pid == std::process::id())
                .unwrap();
            assert!(own.comm.as_deref().unwrap().eq_ignore_ascii_case(name));
            assert!(own.exe_name.as_deref().unwrap().eq_ignore_ascii_case(name));
            let path = own.path.as_deref().unwrap();
            let canonical = |path: &std::path::Path| std::fs::canonicalize(path).unwrap();
            assert_eq!(canonical(path.as_ref()), canonical(&exe), "{path}");
            assert!(own.matches(&format!("{folder}/{name}")));
            assert!(!own.matches(&format!("not-{folder}/{name}")));
            assert!(processes.len() > 1);
        }
    }

    /// The creation time comes from a reserved field. If its offset is ever
    /// wrong, paths are still right but read on every call; this catches it.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_list_creation_times_match_get_process_times() {
        let mut list = vec![0u64; 1024];
        let len = platform::query(&mut list).unwrap();
        let entries = platform::parse(&platform::as_bytes(&list)[..len]).unwrap();
        let own = entries
            .iter()
            .find(|entry| entry.pid == std::process::id())
            .unwrap();
        assert!(own.created > 0);
        assert_eq!(Some(own.created), platform::own_creation_time());
    }

    #[cfg(target_os = "windows")]
    fn windows_entry(pid: u32, created: i64) -> platform::Entry {
        platform::Entry {
            pid,
            created,
            name: Some("DarkSoulsII.exe".into()),
        }
    }

    /// A process ID that Windows hands to a new process gets its own path.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_paths_are_read_once_per_process_and_again_for_a_reused_id() {
        let vanilla = r"D:\Steam\steamapps\common\Dark Souls II\Game\DarkSoulsII.exe";
        let sotfs = r"D:\Steam\steamapps\common\Dark Souls II Scholar of the First Sin\Game\DarkSoulsII.exe";
        let mut paths = std::collections::HashMap::new();
        let mut reads = Vec::new();

        let first = platform::resolve(&[windows_entry(7, 100)], &mut paths, true, |pid| {
            reads.push(pid);
            Some(vanilla.into())
        });
        assert_eq!(first[0].path.as_deref(), Some(vanilla));
        assert_eq!(first[0].exe_name.as_deref(), Some("DarkSoulsII.exe"));
        assert_eq!(first[0].comm.as_deref(), Some("DarkSoulsII.exe"));

        let same = platform::resolve(&[windows_entry(7, 100)], &mut paths, true, |pid| {
            reads.push(pid);
            None
        });
        assert_eq!(same, first);
        assert_eq!(reads, [7]);

        let reused = platform::resolve(&[windows_entry(7, 200)], &mut paths, true, |pid| {
            reads.push(pid);
            Some(sotfs.into())
        });
        assert_eq!(reads, [7, 7]);
        assert!(reused[0].matches("Dark Souls II Scholar of the First Sin/Game/DarkSoulsII.exe"));
        assert!(!reused[0].matches("Dark Souls II/Game/DarkSoulsII.exe"));

        platform::resolve(&[], &mut paths, true, |_| None);
        assert!(paths.is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_failed_and_untrusted_path_reads_are_not_kept() {
        let path = r"C:\Games\game.exe";
        let mut paths = std::collections::HashMap::new();
        let mut reads = 0;
        let mut poll = |trusted, found: bool| {
            platform::resolve(&[windows_entry(7, 100)], &mut paths, trusted, |_| {
                reads += 1;
                found.then(|| path.to_string())
            })
        };

        // Access denied, or the process was still starting: read again on
        // the next call.
        assert_eq!(poll(true, false)[0].path, None);
        assert_eq!(poll(true, true)[0].path.as_deref(), Some(path));
        // Creation times that can't be checked: every path is read.
        assert_eq!(poll(false, true)[0].path.as_deref(), Some(path));
        assert_eq!(poll(false, true)[0].path.as_deref(), Some(path));
        // `poll`'s borrows of `reads` and `paths` end with its last use.
        assert_eq!(reads, 4);
        assert!(paths.is_empty());
    }

    /// Builds a `SystemProcessInformation` list in `list`, as the kernel
    /// does: entries chained by offset, names after them.
    #[cfg(target_os = "windows")]
    fn windows_list(list: &mut [u64], entries: &[(u32, i64, &str)]) {
        use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
        let size = size_of::<SYSTEM_PROCESS_INFORMATION>().next_multiple_of(8);
        let base = list.as_mut_ptr().cast::<u8>();
        let mut names = size * entries.len();
        for (index, (pid, created, name)) in entries.iter().enumerate() {
            let units = name.encode_utf16().collect::<Vec<_>>();
            // SAFETY: SYSTEM_PROCESS_INFORMATION is plain data; all zeroes is
            // a valid value.
            let mut info: SYSTEM_PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            if index + 1 < entries.len() {
                info.NextEntryOffset = size as u32;
            }
            info.Reserved1[24..32].copy_from_slice(&created.to_ne_bytes());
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
        windows_list(&mut list, &[(0, 0, ""), (1234, 42, "DarkSoulsII.exe")]);
        let entries = platform::parse(platform::as_bytes(&list)).unwrap();
        assert_eq!(
            entries,
            [
                platform::Entry {
                    pid: 0,
                    created: 0,
                    name: None,
                },
                platform::Entry {
                    pid: 1234,
                    created: 42,
                    name: Some("DarkSoulsII.exe".into()),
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
