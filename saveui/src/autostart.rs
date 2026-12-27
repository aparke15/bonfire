//! Start on login: an XDG autostart entry on Linux, a `Run` registry value
//! on Windows. Both launch the app with `--minimized`.

use anyhow::Context as _;

pub const MINIMIZED_FLAG: &str = "--minimized";

pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("can't find the app's own executable")?;
    platform::set(enabled, &exe)
}

/// Points an enabled entry at this copy of the app, which may be a newer one
/// in another folder than the copy that made the entry.
pub fn refresh() -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("can't find the app's own executable")?;
    platform::refresh(&exe)
}

#[cfg(not(windows))]
mod platform {
    use super::MINIMIZED_FLAG;
    use crate::{APP_ID, APP_NAME};
    use anyhow::Context as _;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    pub fn set(enabled: bool, exe: &Path) -> anyhow::Result<()> {
        set_in(&dir()?, enabled, exe)
    }

    pub fn refresh(exe: &Path) -> anyhow::Result<()> {
        refresh_in(&dir()?, exe)
    }

    fn dir() -> anyhow::Result<PathBuf> {
        let dirs = directories::BaseDirs::new().context("no home directory")?;
        Ok(dirs.config_dir().join("autostart"))
    }

    fn entry_path(dir: &Path) -> PathBuf {
        dir.join(format!("{APP_ID}.desktop"))
    }

    /// An entry that already starts `exe` is left alone: the desktop may have
    /// turned it off in the file.
    pub(super) fn refresh_in(dir: &Path, exe: &Path) -> anyhow::Result<()> {
        let current = fs::read_to_string(entry_path(dir)).unwrap_or_default();
        let exec = exec_line(exe);
        if current.lines().any(|line| line == exec) {
            return Ok(());
        }
        set_in(dir, true, exe)
    }

    pub(super) fn set_in(dir: &Path, enabled: bool, exe: &Path) -> anyhow::Result<()> {
        let path = entry_path(dir);
        if !enabled {
            return match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error).with_context(|| format!("failed to remove {}", path.display()))
                }
                _ => Ok(()),
            };
        }
        fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
        fs::write(&path, entry(exe)).with_context(|| format!("failed to write {}", path.display()))
    }

    pub(super) fn entry(exe: &Path) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName={APP_NAME}\n{}\nIcon={APP_ID}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
            exec_line(exe)
        )
    }

    fn exec_line(exe: &Path) -> String {
        // Desktop entry Exec quoting: wrap in double quotes, escape `"`, `\`, `` ` `` and `$`.
        let mut quoted = String::from("\"");
        for ch in exe.to_string_lossy().chars() {
            if matches!(ch, '"' | '\\' | '`' | '$') {
                quoted.push('\\');
            }
            quoted.push(ch);
        }
        quoted.push('"');
        format!("Exec={quoted} {MINIMIZED_FLAG}")
    }
}

#[cfg(windows)]
mod platform {
    use super::MINIMIZED_FLAG;
    use anyhow::Context as _;
    use std::path::Path;
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    // The app's first name: a new one would leave the old entry behind and
    // start the app twice.
    const VALUE: &str = "SoftSoulsSaver";

    /// Task Manager keeps its own switch elsewhere, so writing the value
    /// doesn't turn an entry back on.
    pub fn refresh(exe: &Path) -> anyhow::Result<()> {
        set(true, exe)
    }

    pub fn set(enabled: bool, exe: &Path) -> anyhow::Result<()> {
        let (run, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(RUN_KEY)
            .context("failed to open the Run registry key")?;
        if enabled {
            run.set_value(VALUE, &format!("\"{}\" {MINIMIZED_FLAG}", exe.display()))
                .context("failed to add the Run registry value")
        } else {
            match run.delete_value(VALUE) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error).context("failed to remove the Run registry value")
                }
                _ => Ok(()),
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    #[test]
    fn exec_line_quotes_the_path() {
        let entry = super::platform::entry(std::path::Path::new("/opt/my apps/save\"ui"));
        assert!(
            entry.contains("Exec=\"/opt/my apps/save\\\"ui\" --minimized"),
            "{entry}"
        );
    }

    #[test]
    fn an_enabled_entry_follows_the_app_to_a_new_folder() {
        use super::platform::{refresh_in, set_in};
        let temp = savecore::test_support::temp_dir();
        let dir = temp.join("autostart");
        let dir = dir.as_std_path();
        let [old, new] = ["/opt/beta.4/saveui", "/opt/beta.5/saveui"].map(std::path::Path::new);
        let entry = || {
            let file = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap();
            (file.path(), std::fs::read_to_string(file.path()).unwrap())
        };
        set_in(dir, true, old).unwrap();

        refresh_in(dir, new).unwrap();
        let (path, contents) = entry();
        assert!(
            contents.contains("Exec=\"/opt/beta.5/saveui\""),
            "{contents}"
        );

        // Turned off by the desktop.
        let off = contents.replace("enabled=true", "enabled=false");
        std::fs::write(path, &off).unwrap();
        refresh_in(dir, new).unwrap();
        assert_eq!(entry().1, off);
    }
}
