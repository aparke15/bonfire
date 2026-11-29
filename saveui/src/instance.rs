//! One app instance per user. The first instance holds an OS lock on
//! `saveui.lock` and listens on a loopback port written to `saveui.port`;
//! a second launch sends it "show" and exits.

use anyhow::Context as _;
use camino::{Utf8Path, Utf8PathBuf};
use std::{
    fs::{self, File, TryLockError},
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::Duration,
};

const LOCK_FILE: &str = "saveui.lock";
const PORT_FILE: &str = "saveui.port";
const SHOW: &str = "show";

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

/// Becomes the primary instance (calling `on_show` whenever another launch
/// asks for the window), or signals the running one.
pub fn acquire(dir: &Utf8Path, on_show: impl Fn() + Send + 'static) -> anyhow::Result<Instance> {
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
            signal_running(dir);
            return Ok(Instance::Secondary);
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
                if BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == SHOW {
                    on_show();
                }
            }
        })
        .context("failed to start the instance listener")?;
    Ok(Instance::Primary(Guard { _lock: lock }))
}

fn signal_running(dir: &Utf8Path) {
    let Some(port) = fs::read_to_string(dir.join(PORT_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<u16>().ok())
    else {
        return;
    };
    if let Ok(mut stream) =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))
    {
        let _ = writeln!(stream, "{SHOW}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn second_instance_signals_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(dir.path()).unwrap();
        let (tx, rx) = mpsc::channel();

        let first = acquire(dir, move || tx.send(()).unwrap()).unwrap();
        assert!(matches!(first, Instance::Primary(_)));
        assert!(matches!(acquire(dir, || {}).unwrap(), Instance::Secondary));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("first instance was asked to show");
    }
}
