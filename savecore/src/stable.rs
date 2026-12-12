//! Reading save files the game may be writing at the same moment.
//!
//! A snapshot must never capture a half-written save. Each attempt lists the
//! save files, records their size and modification time, reads them, and
//! checks the size and modification time again; an attempt where anything
//! moved is discarded. The read is accepted once two consecutive attempts,
//! [`StableReadPolicy::retry_delay`] apart, produce identical contents
//! (compared by SHA-256). If that doesn't happen within
//! [`StableReadPolicy::timeout`], the read fails. Save formats are not parsed.
//!
//! An empty file is usually a save caught between being truncated and
//! written, so matching reads that hold one are only accepted once the
//! timeout has passed. A save that really is empty is then read as it is:
//! refusing it would also block restoring over it.

use crate::{archive, save_files, snapshot::SnapshotFile};
use anyhow::{Context as _, anyhow};
use camino::Utf8Path;
use std::{
    fs, thread,
    time::{Duration, Instant, SystemTime},
};

/// Timing for [`read_save_files`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StableReadPolicy {
    /// Pause between attempts. Every read takes at least one.
    pub retry_delay: Duration,
    /// Give up when the files haven't settled after this long.
    pub timeout: Duration,
}

impl Default for StableReadPolicy {
    fn default() -> Self {
        Self {
            retry_delay: Duration::from_millis(100),
            timeout: Duration::from_secs(10),
        }
    }
}

/// Relative `/`-separated paths and contents, sorted by path.
pub(crate) type FileContents = Vec<(String, Vec<u8>)>;

/// Save files read in one consistent state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StableFiles {
    /// Relative `/`-separated path and contents, sorted by path.
    pub contents: FileContents,
    /// The same files with sizes and hashes, in the same order.
    pub files: Vec<SnapshotFile>,
}

impl StableFiles {
    fn from_contents(contents: FileContents) -> Self {
        let files = contents
            .iter()
            .map(|(path, bytes)| SnapshotFile {
                path: path.clone(),
                size: bytes.len() as u64,
                sha256: archive::sha256_bytes(bytes),
            })
            .collect();
        Self { contents, files }
    }
}

/// Reads every file under `dir` matching `patterns` once the set has stopped
/// changing.
pub(crate) fn read_save_files(
    dir: &Utf8Path,
    patterns: &[String],
    policy: StableReadPolicy,
) -> anyhow::Result<StableFiles> {
    read_until_stable(policy, || read_once(dir, patterns)).with_context(|| {
        format!(
            "the save files in {dir} kept changing for {:.1}s (the game may be saving); try again in a moment",
            policy.timeout.as_secs_f64()
        )
    })
}

type FileStamp = (String, u64, Option<SystemTime>);

/// One attempt: `None` when a file changed size or modification time while
/// it was being read, or files appeared or disappeared.
fn read_once(dir: &Utf8Path, patterns: &[String]) -> anyhow::Result<Option<FileContents>> {
    let names = save_files::list_save_files(dir, patterns)?;
    let before = stamps(dir, &names)?;
    let contents = names
        .iter()
        .map(|relative| {
            let path = dir.join(relative);
            let bytes = fs::read(&path).with_context(|| format!("failed to read {path}"))?;
            Ok((relative.clone(), bytes))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let unchanged = save_files::list_save_files(dir, patterns)? == names
        && stamps(dir, &names)? == before
        && contents
            .iter()
            .zip(&before)
            .all(|((_, bytes), (_, size, _))| bytes.len() as u64 == *size);
    Ok(unchanged.then_some(contents))
}

fn stamps(dir: &Utf8Path, names: &[String]) -> anyhow::Result<Vec<FileStamp>> {
    names
        .iter()
        .map(|relative| {
            let path = dir.join(relative);
            let meta = fs::metadata(&path).with_context(|| format!("failed to inspect {path}"))?;
            Ok((relative.clone(), meta.len(), meta.modified().ok()))
        })
        .collect()
}

/// Repeats `attempt` until two consecutive successful attempts agree.
/// Errors and torn attempts (`Ok(None)`) are retried until the timeout; the
/// last error is reported if the timeout is reached.
pub(crate) fn read_until_stable(
    policy: StableReadPolicy,
    mut attempt: impl FnMut() -> anyhow::Result<Option<FileContents>>,
) -> anyhow::Result<StableFiles> {
    let deadline = Instant::now() + policy.timeout;
    let mut previous: Option<StableFiles> = None;
    let mut last_error = None;
    loop {
        match attempt() {
            Ok(Some(contents)) => {
                let current = StableFiles::from_contents(contents);
                let may_be_mid_write =
                    current.files.iter().any(|file| file.size == 0) && Instant::now() < deadline;
                if !may_be_mid_write
                    && previous
                        .as_ref()
                        .is_some_and(|previous| previous.files == current.files)
                {
                    return Ok(current);
                }
                previous = Some(current);
            }
            Ok(None) => previous = None,
            Err(error) => {
                previous = None;
                last_error = Some(error);
            }
        }
        if Instant::now() >= deadline {
            return Err(last_error.unwrap_or_else(|| anyhow!("save files never settled")));
        }
        thread::sleep(policy.retry_delay);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) const FAST: StableReadPolicy = StableReadPolicy {
    retry_delay: Duration::from_millis(1),
    timeout: Duration::from_secs(5),
};

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::collections::VecDeque;

    type Attempt = anyhow::Result<Option<FileContents>>;

    fn file(contents: &[u8]) -> Attempt {
        Ok(Some(vec![("ER0000.sl2".into(), contents.to_vec())]))
    }

    fn scripted(
        attempts: Vec<Attempt>,
    ) -> (impl FnMut() -> Attempt, std::rc::Rc<std::cell::Cell<usize>>) {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = calls.clone();
        let mut attempts = VecDeque::from(attempts);
        let next = move || {
            counter.set(counter.get() + 1);
            attempts.pop_front().unwrap_or_else(|| file(b"settled"))
        };
        (next, calls)
    }

    #[test]
    fn two_matching_reads_are_accepted() {
        let (attempt, calls) = scripted(vec![file(b"a"), file(b"a")]);
        let files = read_until_stable(FAST, attempt).unwrap();
        assert_eq!(files.contents[0].1, b"a");
        assert_eq!(files.files[0].size, 1);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn changing_contents_torn_reads_and_errors_are_retried() {
        let (attempt, calls) = scripted(vec![
            file(b"partial"),
            Ok(None),
            file(b"b"),
            Err(anyhow!("sharing violation")),
            file(b"c"),
            file(b"d"),
            file(b"d"),
        ]);
        let files = read_until_stable(FAST, attempt).unwrap();
        assert_eq!(files.contents[0].1, b"d");
        assert_eq!(calls.get(), 7);
    }

    #[test]
    fn a_truncated_save_is_read_once_it_has_been_written() {
        let dir = crate::test_support::temp_dir();
        let save = dir.join("ER0000.sl2");
        // Truncated and not yet written: two reads of it agree.
        fs::write(&save, b"").unwrap();
        let mut attempts = 0;
        let files = read_until_stable(FAST, || {
            attempts += 1;
            if attempts == 4 {
                fs::write(&save, b"new save")?;
            }
            read_once(&dir, &["ER*.sl2".into()])
        })
        .unwrap();
        assert_eq!(files.contents[0].1, b"new save");
    }

    #[test]
    fn a_save_that_stays_empty_is_accepted_at_the_timeout() {
        let policy = StableReadPolicy {
            retry_delay: Duration::from_millis(1),
            timeout: Duration::from_millis(30),
        };
        let started = Instant::now();
        let files = read_until_stable(policy, || file(b"")).unwrap();
        assert!(files.contents[0].1.is_empty());
        assert!(started.elapsed() >= policy.timeout);
    }

    #[test]
    fn a_read_that_never_settles_times_out_with_the_last_error() {
        let policy = StableReadPolicy {
            retry_delay: Duration::from_millis(1),
            timeout: Duration::from_millis(30),
        };
        let mut n = 0u32;
        let err = read_until_stable(policy, || {
            n += 1;
            if n.is_multiple_of(2) {
                bail!("locked by the game")
            }
            file(&n.to_le_bytes())
        })
        .unwrap_err();
        assert!(err.to_string().contains("locked by the game"), "{err}");

        let err = read_until_stable(policy, || Ok(None)).unwrap_err();
        assert!(err.to_string().contains("never settled"), "{err}");
    }

    #[test]
    fn real_files_are_read_with_their_hashes() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("ER0000.sl2"), b"save").unwrap();
        fs::write(dir.join("notes.txt"), b"ignored").unwrap();

        let files = read_save_files(&dir, &["ER*.sl2".into()], FAST).unwrap();
        assert_eq!(
            files.contents,
            vec![("ER0000.sl2".into(), b"save".to_vec())]
        );
        assert_eq!(files.files[0].sha256, archive::sha256_bytes(b"save"));
    }

    #[test]
    fn timeout_error_explains_what_to_do() {
        let dir = crate::test_support::temp_dir();
        let policy = StableReadPolicy {
            retry_delay: Duration::from_millis(1),
            timeout: Duration::ZERO,
        };
        fs::write(dir.join("ER0000.sl2"), b"save").unwrap();
        let err = read_save_files(&dir, &["ER*.sl2".into()], policy).unwrap_err();
        assert!(err.to_string().contains("kept changing"), "{err}");
    }
}
