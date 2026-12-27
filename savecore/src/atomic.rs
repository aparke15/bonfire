//! Writing files so a crash never leaves a half-written one behind.

use anyhow::Context as _;
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    fs,
    io::{self, Write as _},
};

/// Writes `bytes` to `path` atomically: first to `<path>.partial` next to
/// it, synced, then renamed over `path`. Readers see either the old file or
/// the new one, never a mix. Creates missing parent directories.
pub fn atomic_write(path: &Utf8Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create {parent}"))?;
    }
    let partial = Utf8PathBuf::from(format!("{path}.partial"));
    let written = write_synced(&partial, bytes).and_then(|()| {
        fs::rename(&partial, path).with_context(|| format!("failed to move {partial} into place"))
    });
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
    written
}

/// Writes `bytes` to `path` and flushes them to disk.
pub(crate) fn write_synced(path: &Utf8Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut file = fs::File::create(path).with_context(|| format!("failed to write {path}"))?;
    file.write_all(bytes)
        .with_context(|| format!("failed to write {path}"))?;
    file.sync_all()
        .with_context(|| format!("failed to flush {path}"))
}

/// Removes the file at `path`, if there is one.
pub(crate) fn remove_if_exists(path: &Utf8Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("failed to remove {path}"))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_replaces_and_leaves_no_partial() {
        let temp = crate::test_support::temp_dir();
        let path = temp.join("nested/file.json");

        atomic_write(&path, b"one").unwrap();
        atomic_write(&path, b"two").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert!(!temp.join("nested/file.json.partial").exists());
    }

    #[test]
    fn a_failed_write_leaves_no_partial() {
        let temp = crate::test_support::temp_dir();
        let path = temp.join("file.json");
        // A directory in the file's place makes the rename fail.
        fs::create_dir_all(path.join("blocker")).unwrap();

        let err = format!("{:#}", atomic_write(&path, b"one").unwrap_err());

        assert!(err.contains("file.json.partial"), "{err}");
        assert!(!temp.join("file.json.partial").exists());
    }
}
