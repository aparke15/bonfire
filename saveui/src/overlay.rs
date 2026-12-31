//! A small notice drawn over the game for a moment after a quicksave,
//! quickload or quitout: what happened, or why it failed. Windows holds
//! notifications back while a fullscreen game runs, and a sound can't say
//! what was loaded.
//!
//! Windows only. The notice is a window of its own on its own thread (see
//! [`window`]), not an egui viewport: it has to show while the app's window
//! is hidden in the tray, without ever taking the focus or a click from the
//! game and without a place in the taskbar or Alt+Tab. An egui viewport does
//! draw with the main window hidden, but winit gives it a place in Alt+Tab,
//! activates it the second time it is shown, and the whole main window is
//! laid out for each of its frames.
//!
//! [`render`] paints the notice with egui, so it has the app's fonts, theme
//! and icons, and turns the result into pixels without a graphics context.
//! It is the same on every system; only the window is missing elsewhere.
//!
//! A plain quicksave or quickload shows a [`Banner`] instead: a picture
//! across the middle of the screen, in the same window.

pub mod render;
// Tests never put a notice on the screen, which leaves most of it unused.
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod window;

use crate::{
    app_config::AppSettings,
    icons::Icon,
    theme::{self, ThemeColors},
};
use std::time::Duration;

/// Whether this system can show the notice. Settings hides the option where
/// it can't.
pub const SUPPORTED: bool = cfg!(windows);

/// How long a notice stays before it fades out.
const SHOWN_FOR: Duration = Duration::from_millis(1500);
/// The same for a failure, which has a reason to read.
const FAILURE_SHOWN_FOR: Duration = Duration::from_millis(4000);

/// A picture that takes the place of a notice's text: a band across the
/// middle of the screen with large lettering, for the two actions that
/// happen all the time and need no more said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Banner {
    /// "You saved".
    Saved,
    /// "You loaded".
    Loaded,
}

/// What the overlay says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Shown instead of everything below, across the middle of the screen.
    /// Without one the notice is a small panel in the corner.
    pub banner: Option<Banner>,
    /// The game's quick slot marker, or a warning for a failure.
    pub icon: Icon,
    /// Outlined in the error color, and shown for longer.
    pub failed: bool,
    /// One line, such as `Quicksaved`.
    pub headline: String,
    /// Smaller text under it: the reason for a failure, or what to do next.
    pub detail: Option<String>,
    pub colors: ThemeColors,
}

impl Notice {
    pub fn shown_for(&self) -> Duration {
        if self.failed {
            FAILURE_SHOWN_FOR
        } else {
            SHOWN_FOR
        }
    }
}

/// The colors of the theme chosen in `settings`.
pub fn colors(settings: &AppSettings) -> ThemeColors {
    theme::find(&settings.theme, &settings.themes)
        .unwrap_or_else(|| theme::system_colors(system_scheme()))
}

/// Shows `notice` over whatever is in front, in place of the one showing.
/// Returns at once; does nothing where [`SUPPORTED`] is false.
pub fn show(notice: Notice) {
    // Tests run quick actions, and must not put windows on the screen.
    #[cfg(all(windows, not(test)))]
    window::show(notice);
    #[cfg(not(all(windows, not(test))))]
    drop(notice);
}

/// Whether Windows is set to light or dark apps. The overlay has no window
/// of egui's to ask.
#[cfg(windows)]
fn system_scheme() -> eframe::egui::Theme {
    let light = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .is_ok_and(|light| light != 0);
    if light {
        eframe::egui::Theme::Light
    } else {
        eframe::egui::Theme::Dark
    }
}

#[cfg(not(windows))]
fn system_scheme() -> eframe::egui::Theme {
    eframe::egui::Theme::Dark
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_stays_longer_than_a_success() {
        let mut notice = Notice {
            banner: None,
            icon: Icon::Flame,
            failed: false,
            headline: "Quicksaved".into(),
            detail: None,
            colors: theme::system_colors(eframe::egui::Theme::Dark),
        };
        let success = notice.shown_for();
        notice.failed = true;
        assert!(notice.shown_for() > success);
    }

    #[test]
    fn colors_follow_the_chosen_theme() {
        let settings = AppSettings {
            theme: "ember".into(),
            ..AppSettings::default()
        };
        assert_eq!(colors(&settings), theme::built_in("ember").unwrap().colors);
    }
}
