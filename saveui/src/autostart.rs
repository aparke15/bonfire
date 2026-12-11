//! Start on login: an XDG autostart entry on Linux, a `Run` registry value
//! on Windows. Both launch the app with `--minimized`.

use anyhow::Context as _;

pub const MINIMIZED_FLAG: &str = "--minimized";

pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("can't find the app's own executable")?;
    platform::set(enabled, &exe)
}

#[cfg(not(windows))]
mod platform {
    use super::MINIMIZED_FLAG;
    use crate::{APP_ID, APP_NAME};
    use anyhow::Context as _;
    use std::{fs, path::Path};

    pub fn set(enabled: bool, exe: &Path) -> anyhow::Result<()> {
        let dirs = directories::BaseDirs::new().context("no home directory")?;
        let dir = dirs.config_dir().join("autostart");
        let path = dir.join(format!("{APP_ID}.desktop"));
        if !enabled {
            return match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(error).with_context(|| format!("failed to remove {}", path.display()))
                }
                _ => Ok(()),
            };
        }
        fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
        fs::write(&path, entry(exe)).with_context(|| format!("failed to write {}", path.display()))
    }

    pub(super) fn entry(exe: &Path) -> String {
        // Desktop entry Exec quoting: wrap in double quotes, escape `"`, `\`, `` ` `` and `$`.
        let mut quoted = String::from("\"");
        for ch in exe.to_string_lossy().chars() {
            if matches!(ch, '"' | '\\' | '`' | '$') {
                quoted.push('\\');
            }
            quoted.push(ch);
        }
        quoted.push('"');
        format!(
            "[Desktop Entry]\nType=Application\nName={APP_NAME}\nExec={quoted} {MINIMIZED_FLAG}\nIcon={APP_ID}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n"
        )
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
}
