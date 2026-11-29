//! Exclusive lock on the backup root, held for the duration of anything that
//! writes snapshots or save files, so the desktop app, the CLI and
//! auto-backup never interleave writes. The lock is an OS file lock on
//! `<backup root>/.lock`; it is released when the guard drops or the process
//! exits, so a crash can't leave it stuck.

use anyhow::{Context as _, bail};
use camino::Utf8Path;
use std::{
    fs::{self, File, TryLockError},
    thread,
    time::{Duration, Instant},
};

pub const LOCK_FILE: &str = ".lock";

#[derive(Debug)]
pub struct BackupRootLock {
    _file: File,
}

impl BackupRootLock {
    /// Waits up to `timeout` for the lock.
    pub fn acquire(backup_root: &Utf8Path, timeout: Duration) -> anyhow::Result<Self> {
        fs::create_dir_all(backup_root)
            .with_context(|| format!("failed to create backup root {backup_root}"))?;
        let path = backup_root.join(LOCK_FILE);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("failed to open {path}"))?;
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50))
                }
                Err(TryLockError::WouldBlock) => {
                    bail!(
                        "another soft-souls process is writing to {backup_root}; try again once it finishes"
                    )
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error).with_context(|| format!("failed to lock {path}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_times_out_until_first_is_dropped() {
        let root = crate::test_support::temp_dir();
        let first = BackupRootLock::acquire(&root, Duration::ZERO).unwrap();

        let err = BackupRootLock::acquire(&root, Duration::from_millis(100)).unwrap_err();
        assert!(err.to_string().contains("another soft-souls process"));

        drop(first);
        BackupRootLock::acquire(&root, Duration::ZERO).unwrap();
    }
}
