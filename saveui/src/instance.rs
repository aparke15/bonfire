//! One app instance per user. The first instance holds an OS lock on
//! `saveui.lock` and listens on a loopback port written to `saveui.port`;
//! a second launch sends it "show" and exits.
//!
//! A second launch as administrator asks to take over instead ("replace"),
//! because the running instance can't become administrator. The running one
//! answers "quitting" and quits, unless it already is administrator. It
//! answers nothing then, like versions that don't know "replace", and the
//! second launch falls back to "show".

use anyhow::Context as _;
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    fs::{self, File, TryLockError},
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

const LOCK_FILE: &str = "saveui.lock";
const PORT_FILE: &str = "saveui.port";
const SHOW: &str = "show";
const REPLACE: &str = "replace";
const QUITTING: &str = "quitting";
/// How long a running instance gets to finish its work and quit.
const QUIT_TIMEOUT: Duration = Duration::from_secs(15);

/// What another launch asks of the running instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Show,
    /// Quit, so the launch can take over.
    Quit,
}

pub enum Instance {
    /// This process is the app. Keep the guard alive for the whole run.
    Primary(Guard),
    /// Another instance is running and was asked to show its window.
    Secondary,
}

pub struct Guard {
    _lock: File,
}

/// The directory for the lock and port files.
pub fn runtime_dir() -> Option<Utf8PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "soft-souls")?;
    Utf8PathBuf::from_path_buf(dirs.data_local_dir().to_path_buf()).ok()
}

/// Becomes the primary instance (calling `on_request` whenever another
/// launch asks for something), or signals the running one. `admin` says
/// whether this process runs as administrator.
pub fn acquire(
    dir: &Utf8Path,
    admin: bool,
    on_request: impl Fn(Request) + Send + 'static,
) -> anyhow::Result<Instance> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {dir}"))?;
    let lock_path = dir.join(LOCK_FILE);
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("failed to open {lock_path}"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let replaced = admin && ask_to_quit(dir) && wait_for_lock(&lock);
            if !replaced {
                send(dir, SHOW);
                return Ok(Instance::Secondary);
            }
        }
        Err(TryLockError::Error(error)) => {
            return Err(error).with_context(|| format!("failed to lock {lock_path}"));
        }
    }

    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("failed to open the instance port")?;
    let port = listener.local_addr()?.port();
    fs::write(dir.join(PORT_FILE), port.to_string())
        .context("failed to write the instance port")?;
    thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                match line.trim() {
                    SHOW => on_request(Request::Show),
                    REPLACE if !admin => {
                        let _ = writeln!(&stream, "{QUITTING}");
                        on_request(Request::Quit);
                    }
                    _ => {}
                }
            }
        })
        .context("failed to start the instance listener")?;
    Ok(Instance::Primary(Guard { _lock: lock }))
}

/// Sends the running instance a line.
fn send(dir: &Utf8Path, message: &str) -> Option<TcpStream> {
    let port = fs::read_to_string(dir.join(PORT_FILE))
        .ok()?
        .trim()
        .parse::<u16>()
        .ok()?;
    let timeout = Duration::from_secs(2);
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    writeln!(stream, "{message}").ok()?;
    Some(stream)
}

/// Whether the running instance agreed to quit.
fn ask_to_quit(dir: &Utf8Path) -> bool {
    let Some(stream) = send(dir, REPLACE) else {
        return false;
    };
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).is_ok() && answer.trim() == QUITTING
}

/// Takes the lock once the instance holding it has quit.
fn wait_for_lock(lock: &File) -> bool {
    let deadline = Instant::now() + QUIT_TIMEOUT;
    while Instant::now() < deadline {
        if lock.try_lock().is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver};

    const WAIT: Duration = Duration::from_secs(5);

    /// A primary instance in `dir` and the requests it gets.
    fn primary(dir: &Utf8Path, admin: bool) -> (Instance, Receiver<Request>) {
        let (tx, rx) = mpsc::channel();
        let instance = acquire(dir, admin, move |request| tx.send(request).unwrap()).unwrap();
        assert!(matches!(instance, Instance::Primary(_)));
        (instance, rx)
    }

    #[test]
    fn second_instance_signals_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(dir.path()).unwrap();
        for (first, second) in [(false, false), (true, false), (true, true)] {
            let (_first, requests) = primary(dir, first);
            assert!(matches!(
                acquire(dir, second, |_| {}).unwrap(),
                Instance::Secondary
            ));
            assert_eq!(requests.recv_timeout(WAIT), Ok(Request::Show));
        }
    }

    #[test]
    fn an_administrator_instance_takes_over_from_one_that_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(dir.path()).unwrap();
        let (first, requests) = primary(dir, false);
        let second = {
            let dir = dir.to_owned();
            thread::spawn(move || acquire(&dir, true, |_| {}).unwrap())
        };
        assert_eq!(requests.recv_timeout(WAIT), Ok(Request::Quit));
        assert!(!second.is_finished(), "it waits for the first to quit");
        drop(first);
        assert!(matches!(second.join().unwrap(), Instance::Primary(_)));
    }
}
