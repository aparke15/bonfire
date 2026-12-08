//! Desktop notifications and sounds for quicksave / quickload. Best effort:
//! a missing notification server or sound player is not an error worth
//! showing.

use crate::APP_ID;

pub fn show(summary: &str, body: &str) {
    let summary = summary.to_string();
    let body = body.to_string();
    // The D-Bus round trip can block; never do it on the caller's thread.
    std::thread::spawn(move || {
        let mut notification = notify_rust::Notification::new();
        notification
            .appname("Soft Souls Saver")
            .summary(&summary)
            .body(&body)
            .timeout(notify_rust::Timeout::Milliseconds(4000));
        #[cfg(target_os = "linux")]
        notification.hint(notify_rust::Hint::DesktopEntry(APP_ID.into()));
        #[cfg(not(target_os = "linux"))]
        let _ = APP_ID;
        let _ = notification.show();
    });
}

/// A short sound: audible feedback in a fullscreen game, where Windows
/// holds notifications back.
pub fn sound(success: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            System::Diagnostics::Debug::MessageBeep,
            UI::WindowsAndMessaging::{MB_ICONHAND, MB_OK},
        };
        // The system sounds "Default Beep" and "Critical Stop".
        // SAFETY: plain Win32 call with a valid style constant.
        unsafe { MessageBeep(if success { MB_OK } else { MB_ICONHAND }) };
    }
    #[cfg(target_os = "linux")]
    {
        // libcanberra's player plays freedesktop theme sounds where installed.
        let id = if success { "complete" } else { "dialog-error" };
        std::thread::spawn(move || {
            let _ = std::process::Command::new("canberra-gtk-play")
                .args(["-i", id])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }
}
