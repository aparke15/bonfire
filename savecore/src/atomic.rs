//! Writing files so a crash never leaves a half-written one behind.

use anyhow::Context as _;
use camino::{Utf8Path, Utf8PathBuf};
use std::fs;

/// Writes `bytes` to `path` atomically: first to `<path>.partial` next to
/// it, then renamed over `path`. Readers see either the old file or the new
/// one, never a mix. Creates missing parent directories.
pub fn atomic_write(path: &Utf8Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create {parent}"))?;
    }
    let partial = Utf8PathBuf::from(format!("{path}.partial"));
    fs::write(&partial, bytes).with_context(|| format!("failed to write {partial}"))?;
    fs::rename(&partial, path).with_context(|| format!("failed to move {partial} into place"))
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
}
