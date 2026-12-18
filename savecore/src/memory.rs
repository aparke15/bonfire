//! Reading and writing a running game's memory, for instant quitout
//! ([`crate::quitout`]).
//!
//! - Windows: `ReadProcessMemory` / `WriteProcessMemory` on a process
//!   handle; the loaded modules come from a Toolhelp snapshot. Windows
//!   refuses the handle when the game runs as administrator and Bonfire
//!   doesn't, and Easy Anti-Cheat strips it from protected games.
//! - Linux: `/proc/<pid>/mem`, read and written at the address as the file
//!   offset; the modules come from `/proc/<pid>/maps`, where Wine maps a PE
//!   image's headers from its file at the image base. The kernel allows it
//!   under the same rules as `ptrace`, which Yama's
//!   `kernel.yama.ptrace_scope` usually narrows to the game's own parent.

use std::io;

/// An executable image loaded in a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// File name, such as `eldenring.exe`.
    pub name: String,
    /// Where its headers start.
    pub base: u64,
}

/// One open process.
pub trait ProcessMemory {
    /// Fills `buf` from `address`, or fails without a partial read.
    fn read(&self, address: u64, buf: &mut [u8]) -> io::Result<()>;
    fn write(&self, address: u64, bytes: &[u8]) -> io::Result<()>;
    /// The modules loaded in the process.
    fn modules(&self) -> anyhow::Result<Vec<Module>>;
}

/// Opens processes' memory: the platform's own, or a fake in tests.
pub trait MemoryProvider: Send + Sync {
    /// Fails with an explanation the player can act on.
    fn open(&self, pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformMemoryProvider;

impl MemoryProvider for PlatformMemoryProvider {
    fn open(&self, pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>> {
        platform::open(pid)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Module, ProcessMemory};
    use anyhow::{Context as _, anyhow};
    use std::{
        fs::{self, File},
        io,
        os::unix::fs::FileExt,
    };

    pub fn open(pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>> {
        let path = format!("/proc/{pid}/mem");
        match File::options().read(true).write(true).open(&path) {
            Ok(file) => Ok(Box::new(ProcMem { pid, file })),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                Err(anyhow!(denied_message()))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(anyhow!("the game exited"))
            }
            Err(error) => Err(error).with_context(|| format!("failed to open {path}")),
        }
    }

    /// Why Linux refused, and what changes it.
    fn denied_message() -> String {
        let scope = fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
            .ok()
            .and_then(|text| text.trim().parse::<u8>().ok());
        match scope {
            Some(3) => "Linux doesn't let any program open another's memory on this system \
                 (kernel.yama.ptrace_scope = 3, which only a reboot resets)"
                .into(),
            Some(scope) => format!(
                "Linux didn't let Bonfire open the game's memory (kernel.yama.ptrace_scope = \
                 {scope}). Run `sudo sysctl kernel.yama.ptrace_scope=0` to allow it until the \
                 next reboot, or see \"Instant quitout\" in the user guide"
            ),
            None => "Linux didn't let Bonfire open the game's memory; see \"Instant quitout\" \
                 in the user guide"
                .into(),
        }
    }

    struct ProcMem {
        pid: u32,
        file: File,
    }

    impl ProcessMemory for ProcMem {
        fn read(&self, address: u64, buf: &mut [u8]) -> io::Result<()> {
            self.file.read_exact_at(buf, address)
        }

        fn write(&self, address: u64, bytes: &[u8]) -> io::Result<()> {
            self.file.write_all_at(bytes, address)
        }

        fn modules(&self) -> anyhow::Result<Vec<Module>> {
            let path = format!("/proc/{}/maps", self.pid);
            let maps =
                fs::read_to_string(&path).with_context(|| format!("failed to read {path}"))?;
            Ok(parse_maps(&maps))
        }
    }

    /// The file-backed mappings that start at offset 0 of their file: an
    /// image's headers. The first one per file is its base.
    pub(super) fn parse_maps(maps: &str) -> Vec<Module> {
        let mut modules: Vec<Module> = Vec::new();
        for line in maps.lines() {
            // start-end perms offset dev inode path (the path may hold spaces)
            let mut fields = line.splitn(6, ' ');
            let (Some(range), Some(_perms), Some(offset), Some(_dev), Some(_inode), Some(path)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let path = path.trim_start().trim_end_matches(" (deleted)");
            if !path.starts_with('/') || u64::from_str_radix(offset, 16) != Ok(0) {
                continue;
            }
            let Some(base) = range
                .split_once('-')
                .and_then(|(start, _)| u64::from_str_radix(start, 16).ok())
            else {
                continue;
            };
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            if !modules.iter().any(|module| module.name == name) {
                modules.push(Module { name, base });
            }
        }
        modules
    }
}

#[cfg(windows)]
mod platform {
    use super::{Module, ProcessMemory};
    use anyhow::anyhow;
    use std::{ffi::c_void, io, mem::size_of};
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::{
            Diagnostics::{
                Debug::{ReadProcessMemory, WriteProcessMemory},
                ToolHelp::{
                    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
                    TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
                },
            },
            Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION,
                PROCESS_VM_READ, PROCESS_VM_WRITE,
            },
        },
    };

    pub fn open(pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>> {
        let access = PROCESS_VM_READ
            | PROCESS_VM_WRITE
            | PROCESS_VM_OPERATION
            | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: plain call; the handle is closed on drop.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            // SAFETY: reads this thread's last error.
            let code = unsafe { GetLastError() };
            if code == ERROR_ACCESS_DENIED {
                return Err(anyhow!(
                    "Windows didn't let Bonfire open the game's memory. If the game runs as \
                     administrator, run Bonfire as administrator too; a game running with \
                     Easy Anti-Cheat can't be opened at all"
                ));
            }
            return Err(anyhow!(
                "failed to open the game's memory: {}",
                io::Error::from_raw_os_error(code as i32)
            ));
        }
        Ok(Box::new(ProcessHandle { pid, handle }))
    }

    struct ProcessHandle {
        pid: u32,
        handle: HANDLE,
    }

    impl Drop for ProcessHandle {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenProcess and is closed once.
            unsafe { CloseHandle(self.handle) };
        }
    }

    impl ProcessMemory for ProcessHandle {
        fn read(&self, address: u64, buf: &mut [u8]) -> io::Result<()> {
            let mut done = 0usize;
            // SAFETY: `buf` is valid for `buf.len()` bytes; the address is in
            // the other process, which the call checks.
            let ok = unsafe {
                ReadProcessMemory(
                    self.handle,
                    address as usize as *const c_void,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    &mut done,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if done != buf.len() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(())
        }

        fn write(&self, address: u64, bytes: &[u8]) -> io::Result<()> {
            let mut done = 0usize;
            // SAFETY: as in `read`.
            let ok = unsafe {
                WriteProcessMemory(
                    self.handle,
                    address as usize as *const c_void,
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    &mut done,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if done != bytes.len() {
                return Err(io::ErrorKind::WriteZero.into());
            }
            Ok(())
        }

        fn modules(&self) -> anyhow::Result<Vec<Module>> {
            // The snapshot can fail with ERROR_BAD_LENGTH while the process
            // is loading modules; trying again is the documented answer.
            let mut snapshot = INVALID_HANDLE_VALUE;
            for _ in 0..5 {
                // SAFETY: plain call; the handle is closed below.
                snapshot = unsafe {
                    CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, self.pid)
                };
                if snapshot != INVALID_HANDLE_VALUE {
                    break;
                }
            }
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(anyhow!(
                    "failed to list the game's modules: {}",
                    io::Error::last_os_error()
                ));
            }
            let mut modules = Vec::new();
            // SAFETY: MODULEENTRY32W is plain data; dwSize is set as required.
            let mut entry: MODULEENTRY32W = unsafe { std::mem::zeroed() };
            entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
            // SAFETY: `entry` is a valid, sized MODULEENTRY32W.
            let mut more = unsafe { Module32FirstW(snapshot, &mut entry) } != 0;
            while more {
                let len = entry
                    .szModule
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(entry.szModule.len());
                modules.push(Module {
                    name: String::from_utf16_lossy(&entry.szModule[..len]),
                    base: entry.modBaseAddr as usize as u64,
                });
                // SAFETY: as above.
                more = unsafe { Module32NextW(snapshot, &mut entry) } != 0;
            }
            // SAFETY: the snapshot handle is closed once.
            unsafe { CloseHandle(snapshot) };
            Ok(modules)
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::ProcessMemory;

    pub fn open(_pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>> {
        anyhow::bail!("instant quitout works on Windows and Linux only")
    }
}

/// The real platform, tried on the test process itself.
#[cfg(all(test, any(target_os = "linux", windows)))]
mod platform_tests {
    use super::*;

    #[test]
    fn reads_and_writes_its_own_memory() {
        let buffer = Box::into_raw(Box::new([1u8, 2, 3, 4]));
        let address = buffer as u64;
        let memory = PlatformMemoryProvider.open(std::process::id()).unwrap();

        let mut read = [0u8; 4];
        memory.read(address, &mut read).unwrap();
        assert_eq!(read, [1, 2, 3, 4]);
        memory.write(address + 1, &[9, 9]).unwrap();

        // SAFETY: `buffer` is live and only changed through `memory` above.
        let now = unsafe { buffer.read_volatile() };
        // SAFETY: from `Box::into_raw` above, freed once.
        drop(unsafe { Box::from_raw(buffer) });
        assert_eq!(now, [1, 9, 9, 4]);
    }

    #[test]
    fn lists_its_own_executable() {
        let memory = PlatformMemoryProvider.open(std::process::id()).unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let modules = memory.modules().unwrap();
        assert!(
            modules
                .iter()
                .any(|module| module.name.eq_ignore_ascii_case(name) && module.base != 0),
            "{name} not in {modules:?}"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Module, platform::parse_maps};

    #[test]
    fn maps_yield_each_image_base_once() {
        let maps = "\
140000000-140001000 r--p 00000000 103:02 1234 /home/me/.steam/steam/steamapps/common/ELDEN RING/Game/eldenring.exe
140001000-142000000 r-xp 00000000 00:00 0
142000000-142100000 rw-p 00001000 103:02 1234 /home/me/.steam/steam/steamapps/common/ELDEN RING/Game/eldenring.exe
7f0000000000-7f0000001000 r--p 00000000 103:02 99 /usr/lib/libc.so.6
7f0000001000-7f0000002000 r-xp 00001000 103:02 99 /usr/lib/libc.so.6
7f0000100000-7f0000101000 rw-p 00000000 00:00 0 [heap]
7f0000200000-7f0000201000 r--p 00000000 103:02 77 /tmp/old.dll (deleted)
";
        assert_eq!(
            parse_maps(maps),
            [
                Module {
                    name: "eldenring.exe".into(),
                    base: 0x1_4000_0000,
                },
                Module {
                    name: "libc.so.6".into(),
                    base: 0x7f00_0000_0000,
                },
                Module {
                    name: "old.dll".into(),
                    base: 0x7f00_0020_0000,
                },
            ]
        );
    }
}
