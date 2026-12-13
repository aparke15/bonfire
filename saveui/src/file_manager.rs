//! Showing a file or folder in the desktop's file manager.

use std::{io, path::Path, process::Command};

/// Opens the file manager at `path`'s parent with `path` selected where the
/// desktop can, otherwise just its parent. Blocks until the request is sent,
/// so call it off the UI thread.
pub fn show_item(path: &Path) -> io::Result<()> {
    platform::show_item(path)
}

/// Opens `path` itself in the file manager. Call it off the UI thread.
pub fn open_folder(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    if !path.metadata()?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    platform::open_folder(&path)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::process::CommandExt;

    pub fn show_item(path: &Path) -> io::Result<()> {
        // Explorer parses its own command line: the quotes must sit around
        // the path only, which Command's own quoting wouldn't do. Its exit
        // code means nothing, so it isn't waited for.
        let path = path.to_string_lossy().replace('/', "\\");
        Command::new("explorer")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map(drop)
    }

    pub fn open_folder(path: &Path) -> io::Result<()> {
        let mut quoted = std::ffi::OsString::from("\"");
        quoted.push(path);
        quoted.push("\"");
        Command::new("explorer").raw_arg(quoted).spawn().map(drop)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn show_item(path: &Path) -> io::Result<()> {
        status(Command::new("open").arg("-R").arg(path))
    }

    pub fn open_folder(path: &Path) -> io::Result<()> {
        status(Command::new("open").arg(path))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    pub fn show_item(path: &Path) -> io::Result<()> {
        // The FileManager1 interface selects the item (Nautilus, Dolphin,
        // Nemo, Thunar…). Without a file manager that offers it, open the
        // containing folder instead.
        let uri = file_uri(path.as_os_str().as_bytes());
        let selected = status(Command::new("dbus-send").args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{uri}"),
            "string:",
        ]));
        if selected.is_ok() {
            return Ok(());
        }
        open_folder(path.parent().unwrap_or(path))
    }

    pub fn open_folder(path: &Path) -> io::Result<()> {
        status(Command::new("xdg-open").arg(path))
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    use super::*;

    pub fn show_item(_path: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no file manager on this platform",
        ))
    }

    pub fn open_folder(path: &Path) -> io::Result<()> {
        show_item(path)
    }
}

/// Runs `command` quietly and fails unless it exits successfully.
#[cfg(unix)]
fn status(command: &mut Command) -> io::Result<()> {
    use std::process::Stdio;
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{:?} failed ({status})",
            command.get_program()
        )))
    }
}

/// A `file://` URI for an absolute path. Everything but unreserved
/// characters and `/` is percent-encoded, commas too, since `dbus-send`
/// splits arrays on them.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn file_uri(path: &[u8]) -> String {
    let mut uri = String::from("file://");
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_escape_spaces_commas_and_unicode() {
        assert_eq!(
            file_uri("/home/me/Bonfire backups/er/a,b".as_bytes()),
            "file:///home/me/Bonfire%20backups/er/a%2Cb"
        );
        assert_eq!(file_uri("/é".as_bytes()), "file:///%C3%A9");
        assert_eq!(
            file_uri(b"/er/20000101T000000.000Z_x~y"),
            "file:///er/20000101T000000.000Z_x~y"
        );
    }
}
