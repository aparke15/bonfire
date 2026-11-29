//! Desktop notifications for quicksave / quickload. Best effort: a missing
//! notification server is not an error worth showing.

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
