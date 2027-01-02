//! Whether the hotkeys are on.
//!
//! The keys are the app's only while a supported game runs and, on Windows,
//! while that game's window is in front. The rest of the time other programs
//! get them. [`keys_on`] is the rule; a [`Gate`] holds what it is asked
//! about. The hub's poll of the running games feeds the gate, and every
//! source of key presses asks it before acting.

use std::{collections::BTreeSet, sync::Mutex};

/// Where the keyboard is, as far as the hotkeys care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The keys work whichever window is in front (Linux).
    Any,
    /// The process whose window is in front, if there is one (Windows).
    Process(Option<u32>),
}

/// The rule: the keys are on while a supported game runs, and where the
/// focus counts, while a game's window has it. `games` holds the process IDs
/// of the running supported games.
pub fn keys_on(games: &BTreeSet<u32>, focus: Focus) -> bool {
    match focus {
        Focus::Any => !games.is_empty(),
        Focus::Process(front) => front.is_some_and(|pid| games.contains(&pid)),
    }
}

/// The focus right now.
pub fn focus() -> Focus {
    #[cfg(windows)]
    return Focus::Process(windows::foreground_process());
    #[cfg(not(windows))]
    Focus::Any
}

type Listener = Box<dyn Fn() + Send>;

/// The running games' processes, shared by the hub (which finds them) and
/// the hotkeys.
#[derive(Default)]
pub struct Gate {
    games: Mutex<BTreeSet<u32>>,
    listener: Mutex<Option<Listener>>,
}

impl Gate {
    /// Whether the keys are on at this moment.
    pub fn on(&self) -> bool {
        keys_on(&self.games.lock().unwrap(), focus())
    }

    /// Whether a bound key pressed now should act. Also has the keys checked
    /// against the rule, in case a change of window went unnoticed.
    pub fn pressed(&self) -> bool {
        let on = self.on();
        self.changed();
        on
    }

    pub fn any_game(&self) -> bool {
        !self.games.lock().unwrap().is_empty()
    }

    /// From the hub's poll: the process IDs of the running supported games.
    pub fn set_games(&self, pids: BTreeSet<u32>) {
        {
            let mut games = self.games.lock().unwrap();
            if *games == pids {
                return;
            }
            *games = pids;
        }
        self.changed();
    }

    /// `listener` is called, on any thread, when the keys may need taking
    /// or letting go.
    pub fn listen(&self, listener: Listener) {
        *self.listener.lock().unwrap() = Some(listener);
    }

    fn changed(&self) {
        if let Some(listener) = self.listener.lock().unwrap().as_ref() {
            listener();
        }
    }

    /// The process IDs of the running supported games.
    #[cfg(any(test, target_os = "linux"))]
    pub(crate) fn games(&self) -> BTreeSet<u32> {
        self.games.lock().unwrap().clone()
    }
}

#[cfg(windows)]
pub mod windows {
    use windows_sys::Win32::UI::{
        Accessibility::{SetWinEventHook, WINEVENTPROC},
        WindowsAndMessaging::{
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, GetForegroundWindow,
            GetWindowThreadProcessId, WINEVENT_OUTOFCONTEXT,
        },
    };

    /// The process whose window is in front. `None` for the moment between
    /// two windows, when there is none.
    pub fn foreground_process() -> Option<u32> {
        let mut pid = 0;
        // SAFETY: plain queries; a window that has just closed yields 0.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            GetWindowThreadProcessId(window, &mut pid);
        }
        (pid != 0).then_some(pid)
    }

    /// Has `callback` called on this thread, from its message loop, when
    /// another window comes to the front. Windows doesn't always report a
    /// window restored from the taskbar as that, so those are watched too.
    pub fn watch(callback: WINEVENTPROC) {
        for event in [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND] {
            // SAFETY: the callback is a plain function that lives for the
            // whole program; the hooks last as long as the thread.
            let hook = unsafe {
                SetWinEventHook(
                    event,
                    event,
                    std::ptr::null_mut(),
                    callback,
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if hook.is_null() {
                eprintln!("can't watch which window is in front (event {event})");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn pids(pids: &[u32]) -> BTreeSet<u32> {
        pids.iter().copied().collect()
    }

    #[test]
    fn the_keys_are_off_with_no_game_running() {
        assert!(!keys_on(&pids(&[]), Focus::Any));
        assert!(!keys_on(&pids(&[]), Focus::Process(Some(7))));
        assert!(!keys_on(&pids(&[]), Focus::Process(None)));
    }

    #[test]
    fn where_focus_does_not_count_a_running_game_is_enough() {
        assert!(keys_on(&pids(&[7]), Focus::Any));
    }

    #[test]
    fn where_focus_counts_a_game_must_be_in_front() {
        let games = pids(&[7, 9]);
        assert!(keys_on(&games, Focus::Process(Some(7))));
        assert!(keys_on(&games, Focus::Process(Some(9))));
        // Another program's window, or none between two windows.
        assert!(!keys_on(&games, Focus::Process(Some(8))));
        assert!(!keys_on(&games, Focus::Process(None)));
    }

    #[test]
    fn the_gate_reports_only_real_changes() {
        let gate = Gate::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        gate.listen(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));

        gate.set_games(pids(&[]));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!gate.any_game());
        gate.set_games(pids(&[7]));
        gate.set_games(pids(&[7]));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(gate.any_game());
        gate.set_games(pids(&[]));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // A press has the keys checked again.
        assert!(!gate.pressed());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}
