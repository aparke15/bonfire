//! Reading save files the game may be writing at the same moment.
//!
//! A snapshot must never capture a half-written save. Each attempt lists the
//! save files, records their size and modification time, reads them, and
//! checks the size and modification time again; an attempt where anything
//! moved is discarded. The read is accepted once two consecutive attempts,
//! [`StableReadPolicy::retry_delay`] apart, produce identical contents
//! (compared byte for byte). If that doesn't happen within
//! [`StableReadPolicy::timeout`], the read fails. Save formats are not parsed.
//!
//! Size and modification time only ever reject an attempt, never stand in
//! for reading it: the games rewrite their saves in place at the same size,
//! and modification times can be coarse or updated late. To keep the cost
//! down, an attempt compares each file with the previous attempt's bytes as
//! it reads, so a save that hasn't changed is held in memory once, not
//! twice; and the previous attempt is hashed during the pause, so an
//! accepted read needs no hashing afterwards.
//!
//! An empty file is usually a save caught between being truncated and
//! written, so matching reads that hold one are only accepted once the
//! timeout has passed. A save that really is empty is then read as it is:
//! refusing it would also block restoring over it.

use crate::{archive, save_files, snapshot::SnapshotFile};
use anyhow::{Context as _, anyhow};
use camino::Utf8Path;
use glob::Pattern;
use std::{
    fs,
    io::{self, Read as _},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// Timing for [`read_save_files`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StableReadPolicy {
    /// Pause between attempts, from the end of one to the start of the next.
    /// Every read takes at least one. Hashing what an attempt read is done
    /// during it, and makes it longer only if the hashing takes longer.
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
    let patterns = save_files::compile_patterns(patterns);
    let mut chunk = vec![0; COMPARE_CHUNK];
    read_until_unchanged(policy, |previous| {
        read_once(dir, &patterns, previous, &mut chunk)
    })
    .with_context(|| {
        format!(
            "the save files in {dir} kept changing for {:.1}s (the game may be saving); try again in a moment",
            policy.timeout.as_secs_f64()
        )
    })
}

/// How much of a file a comparing read holds at a time.
const COMPARE_CHUNK: usize = 1 << 20;

type FileStamp = (String, u64, Option<SystemTime>);

/// What one attempt read, measured against the attempt before it.
#[derive(Debug, PartialEq, Eq)]
enum Observation {
    /// Byte for byte what the previous attempt read.
    Unchanged,
    /// Anything else, with everything this attempt read.
    Changed(FileContents),
}

/// One attempt, compared with `previous` (the last attempt's contents) as it
/// reads. `None` when a file changed size or modification time while it was
/// being read, or files appeared or disappeared.
fn read_once(
    dir: &Utf8Path,
    patterns: &[Pattern],
    previous: Option<&FileContents>,
    chunk: &mut [u8],
) -> anyhow::Result<Option<Observation>> {
    let names = save_files::list_matching(dir, patterns)?;
    let before = stamps(dir, &names)?;
    let sizes_match = |contents: &FileContents| {
        contents
            .iter()
            .zip(&before)
            .all(|((_, bytes), (_, size, _))| bytes.len() as u64 == *size)
    };
    // Only an attempt that found the same files can be compared with.
    let previous = previous.filter(|previous| previous.iter().map(|(name, _)| name).eq(&names));
    let observation = match previous {
        Some(previous) => match read_changes(dir, previous, chunk)? {
            // Every file read back exactly as `previous` holds it.
            None => sizes_match(previous).then_some(Observation::Unchanged),
            Some(contents) => sizes_match(&contents).then_some(Observation::Changed(contents)),
        },
        None => {
            let contents = read_files(dir, &names)?;
            sizes_match(&contents).then_some(Observation::Changed(contents))
        }
    };
    let unchanged =
        save_files::list_matching(dir, patterns)? == names && stamps(dir, &names)? == before;
    Ok(observation.filter(|_| unchanged))
}

fn read_files<'a>(
    dir: &Utf8Path,
    names: impl IntoIterator<Item = &'a String>,
) -> anyhow::Result<FileContents> {
    names
        .into_iter()
        .map(|relative| {
            let path = dir.join(relative);
            let bytes = fs::read(&path).with_context(|| format!("failed to read {path}"))?;
            Ok((relative.clone(), bytes))
        })
        .collect()
}

/// Reads the files `previous` holds, comparing each with its bytes there as
/// it goes. `None` when every file is the same; otherwise everything read,
/// with the files before the first difference taken from `previous`, which
/// they matched.
fn read_changes(
    dir: &Utf8Path,
    previous: &FileContents,
    chunk: &mut [u8],
) -> anyhow::Result<Option<FileContents>> {
    for (index, (relative, expected)) in previous.iter().enumerate() {
        let path = dir.join(relative);
        let Some(bytes) = read_if_different(&path, expected, chunk)
            .with_context(|| format!("failed to read {path}"))?
        else {
            continue;
        };
        let mut contents = previous[..index].to_vec();
        contents.push((relative.clone(), bytes));
        contents.extend(read_files(
            dir,
            previous[index + 1..].iter().map(|(name, _)| name),
        )?);
        return Ok(Some(contents));
    }
    Ok(None)
}

/// Reads the file at `path` a chunk at a time, comparing it with `expected`.
/// `None` when it holds exactly `expected`; otherwise its contents, read in
/// full from the first chunk that differs.
fn read_if_different(
    path: &Utf8Path,
    expected: &[u8],
    chunk: &mut [u8],
) -> io::Result<Option<Vec<u8>>> {
    let mut file = fs::File::open(path)?;
    let mut offset = 0;
    loop {
        let read = match file.read(chunk) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if read == 0 {
            // The end of the file: the same length as `expected`, or shorter.
            return Ok((offset < expected.len()).then(|| expected[..offset].to_vec()));
        }
        if expected.get(offset..offset + read) != Some(&chunk[..read]) {
            // Everything before this chunk matched `expected`.
            let mut contents = expected[..offset].to_vec();
            contents.extend_from_slice(&chunk[..read]);
            file.read_to_end(&mut contents)?;
            return Ok(Some(contents));
        }
        offset += read;
    }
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
///
/// Each attempt returns everything it read, so the last two are held at
/// once; [`read_save_files`] compares as it reads instead.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn read_until_stable(
    policy: StableReadPolicy,
    mut attempt: impl FnMut() -> anyhow::Result<Option<FileContents>>,
) -> anyhow::Result<StableFiles> {
    read_until_unchanged(policy, |previous| {
        Ok(attempt()?.map(|contents| {
            if previous == Some(&contents) {
                Observation::Unchanged
            } else {
                Observation::Changed(contents)
            }
        }))
    })
}

/// Repeats `attempt`, handing it the previous attempt's contents, until one
/// reads [`Observation::Unchanged`]. Errors and torn attempts (`Ok(None)`)
/// are retried until the timeout; the last error is reported if the timeout
/// is reached.
fn read_until_unchanged(
    policy: StableReadPolicy,
    mut attempt: impl FnMut(Option<&FileContents>) -> anyhow::Result<Option<Observation>>,
) -> anyhow::Result<StableFiles> {
    let deadline = Instant::now() + policy.timeout;
    // The last attempt's contents, hashed.
    let mut previous: Option<StableFiles> = None;
    let mut last_error = None;
    loop {
        let observed = attempt(previous.as_ref().map(|files| &files.contents));
        let paused = Instant::now();
        match observed {
            Ok(Some(Observation::Unchanged)) => {
                let may_be_mid_write = previous
                    .iter()
                    .flat_map(|files| &files.contents)
                    .any(|(_, bytes)| bytes.is_empty())
                    && Instant::now() < deadline;
                if !may_be_mid_write && let Some(files) = previous.take() {
                    return Ok(files);
                }
            }
            // Hashed now, during the pause: if the next attempt reads the
            // same bytes, these are the hashes of what it accepts.
            Ok(Some(Observation::Changed(contents))) => {
                previous = Some(StableFiles::from_contents(contents));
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
        thread::sleep(policy.retry_delay.saturating_sub(paused.elapsed()));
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
    fn changing_contents_torn_reads_and_errors_are_retried() {
        // Two matching reads are enough.
        let (attempt, calls) = scripted(vec![file(b"a"), file(b"a")]);
        let files = read_until_stable(FAST, attempt).unwrap();
        assert_eq!(files.contents[0].1, b"a");
        assert_eq!(files.files[0].size, 1);
        assert_eq!(calls.get(), 2);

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
        assert_eq!(files.files[0].sha256, archive::sha256_bytes(b"d"));
        assert_eq!(calls.get(), 7);
    }

    #[test]
    fn a_truncated_save_is_read_once_it_has_been_written() {
        let dir = crate::test_support::temp_dir();
        let save = dir.join("ER0000.sl2");
        // Truncated and not yet written: two reads of it agree.
        fs::write(&save, b"").unwrap();
        let patterns = save_files::compile_patterns(&["ER*.sl2".into()]);
        let mut chunk = [0; 4];
        let mut attempts = 0;
        let files = read_until_unchanged(FAST, |previous| {
            attempts += 1;
            if attempts == 4 {
                fs::write(&save, b"new save")?;
            }
            read_once(&dir, &patterns, previous, &mut chunk)
        })
        .unwrap();
        assert_eq!(files.contents[0].1, b"new save");
        assert_eq!(files.files[0].sha256, archive::sha256_bytes(b"new save"));
    }

    /// A game rewrites its save in place at the same size, and the
    /// modification time may not move (coarse clocks, late updates): only
    /// the bytes show the change, and a change is never accepted until a
    /// later read agrees with it.
    #[test]
    fn a_rewrite_at_the_same_size_and_time_is_caught() {
        let dir = crate::test_support::temp_dir();
        let save = dir.join("ER0000.sl2");
        let backup = dir.join("ER0000.sl2.bak");
        fs::write(&save, b"main save").unwrap();
        fs::write(&backup, b"old backup").unwrap();
        let patterns = save_files::compile_patterns(&["ER*.sl2".into(), "ER*.sl2.bak".into()]);
        let names = vec!["ER0000.sl2".to_string(), "ER0000.sl2.bak".to_string()];
        let mut chunk = [0; 3];
        let mut attempts = 0;
        let files = read_until_unchanged(FAST, |previous| {
            attempts += 1;
            if attempts == 2 {
                let stamped = stamps(&dir, &names)?;
                let modified = fs::metadata(&backup)?.modified()?;
                fs::write(&backup, b"new backup")?;
                fs::File::options()
                    .write(true)
                    .open(&backup)?
                    .set_modified(modified)?;
                assert_eq!(
                    stamps(&dir, &names)?,
                    stamped,
                    "size and time are unchanged"
                );
            }
            read_once(&dir, &patterns, previous, &mut chunk)
        })
        .unwrap();
        assert_eq!(attempts, 3, "the read that saw the change needed a second");
        assert_eq!(
            files.contents,
            vec![
                ("ER0000.sl2".into(), b"main save".to_vec()),
                ("ER0000.sl2.bak".into(), b"new backup".to_vec()),
            ]
        );
        assert_eq!(files.files[1].sha256, archive::sha256_bytes(b"new backup"));
    }

    #[test]
    fn a_comparing_read_returns_everything_it_read() {
        let dir = crate::test_support::temp_dir();
        let patterns = save_files::compile_patterns(&["*.sl2".into()]);
        let mut chunk = [0; 3];
        let mut read = |previous: Option<&FileContents>| {
            read_once(&dir, &patterns, previous, &mut chunk)
                .unwrap()
                .unwrap()
        };
        let contents = |files: &[(&str, &[u8])]| -> FileContents {
            files
                .iter()
                .map(|(name, bytes)| (name.to_string(), bytes.to_vec()))
                .collect()
        };
        fs::write(dir.join("a.sl2"), b"first file").unwrap();
        fs::write(dir.join("b.sl2"), b"second").unwrap();
        let first = contents(&[("a.sl2", b"first file"), ("b.sl2", b"second")]);
        assert_eq!(read(None), Observation::Changed(first.clone()));
        assert_eq!(read(Some(&first)), Observation::Unchanged);

        // A difference in a later file keeps the earlier ones.
        fs::write(dir.join("b.sl2"), b"SECOND").unwrap();
        let second = contents(&[("a.sl2", b"first file"), ("b.sl2", b"SECOND")]);
        assert_eq!(read(Some(&first)), Observation::Changed(second.clone()));

        // A difference in an earlier file reads the later ones in full.
        fs::write(dir.join("a.sl2"), b"FIRST file").unwrap();
        let third = contents(&[("a.sl2", b"FIRST file"), ("b.sl2", b"SECOND")]);
        assert_eq!(read(Some(&second)), Observation::Changed(third.clone()));

        // Files that appear or disappear are never compared.
        fs::write(dir.join("c.sl2"), b"third").unwrap();
        let fourth = contents(&[
            ("a.sl2", b"FIRST file"),
            ("b.sl2", b"SECOND"),
            ("c.sl2", b"third"),
        ]);
        assert_eq!(read(Some(&third)), Observation::Changed(fourth.clone()));
        fs::remove_file(dir.join("a.sl2")).unwrap();
        let fifth = contents(&[("b.sl2", b"SECOND"), ("c.sl2", b"third")]);
        assert_eq!(read(Some(&fourth)), Observation::Changed(fifth));
    }

    #[test]
    fn a_file_differs_wherever_its_bytes_do() {
        let dir = crate::test_support::temp_dir();
        let path = dir.join("ER0000.sl2");
        let expected = b"0123456789";
        let cases: [&[u8]; 9] = [
            b"0123456789",
            b"X123456789",
            b"012X456789",
            b"012345678X",
            b"01234567",
            b"012",
            b"0123456789A",
            b"0123456789ABCDEF",
            b"",
        ];
        for chunk_size in [1, 3, 10, 64] {
            let mut chunk = vec![0; chunk_size];
            for contents in cases {
                fs::write(&path, contents).unwrap();
                let read = read_if_different(&path, expected, &mut chunk).unwrap();
                let wanted = (contents != expected).then(|| contents.to_vec());
                assert_eq!(read, wanted, "{contents:?} read {chunk_size} at a time");
            }
            fs::write(&path, b"").unwrap();
            assert_eq!(read_if_different(&path, b"", &mut chunk).unwrap(), None);
        }
    }

    #[test]
    fn every_attempt_waits_the_retry_delay() {
        let policy = StableReadPolicy {
            retry_delay: Duration::from_millis(20),
            timeout: Duration::from_secs(5),
        };
        let mut started = Vec::new();
        let mut attempts = VecDeque::from([file(b"a"), file(b"b"), file(b"b")]);
        let files = read_until_stable(policy, || {
            started.push(Instant::now());
            attempts.pop_front().unwrap()
        })
        .unwrap();
        assert_eq!(files.contents[0].1, b"b");
        assert_eq!(started.len(), 3);
        for pair in started.windows(2) {
            assert!(pair[1] - pair[0] >= policy.retry_delay, "{pair:?}");
        }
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
    fn real_save_files_are_read_and_a_timeout_says_what_to_do() {
        let dir = crate::test_support::temp_dir();
        fs::write(dir.join("ER0000.sl2"), b"save").unwrap();
        fs::write(dir.join("notes.txt"), b"ignored").unwrap();

        let files = read_save_files(&dir, &["ER*.sl2".into()], FAST).unwrap();
        assert_eq!(
            files.contents,
            vec![("ER0000.sl2".into(), b"save".to_vec())]
        );
        assert_eq!(files.files[0].sha256, archive::sha256_bytes(b"save"));

        let policy = StableReadPolicy {
            retry_delay: Duration::from_millis(1),
            timeout: Duration::ZERO,
        };
        let err = read_save_files(&dir, &["ER*.sl2".into()], policy).unwrap_err();
        assert!(err.to_string().contains("kept changing"), "{err}");
    }
}
