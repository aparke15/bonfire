//! Desktop notifications and sounds for quicksave / quickload. Best effort:
//! a missing notification server or sound player is not an error worth
//! showing.

pub fn show(summary: &str, body: &str) {
    let summary = summary.to_string();
    let body = body.to_string();
    // The D-Bus round trip can block; never do it on the caller's thread.
    std::thread::spawn(move || {
        let mut notification = notify_rust::Notification::new();
        notification
            .appname(crate::APP_NAME)
            .summary(&summary)
            .body(&body)
            .timeout(notify_rust::Timeout::Milliseconds(4000));
        #[cfg(target_os = "linux")]
        notification.hint(notify_rust::Hint::DesktopEntry(crate::APP_ID.into()));
        let _ = notification.show();
    });
}

/// The sounds, one per quick action and one for any of them failing. They are
/// the app's own (`scripts/quick-sounds.py` writes them), so they don't
/// depend on the system's sound scheme or theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// Two bright notes going up.
    Quicksave,
    /// Three bright notes going down.
    Quickload,
    /// One soft note sliding down.
    Quitout,
    /// The same low note twice.
    Failure,
}

impl Sound {
    #[cfg(test)]
    const ALL: [Self; 4] = [
        Self::Quicksave,
        Self::Quickload,
        Self::Quitout,
        Self::Failure,
    ];

    /// The sound as a WAV file: 16-bit mono PCM.
    #[cfg_attr(not(any(windows, target_os = "linux", test)), expect(dead_code))]
    fn wav(self) -> &'static [u8] {
        match self {
            Self::Quicksave => include_bytes!("../assets/sounds/quicksave.wav"),
            Self::Quickload => include_bytes!("../assets/sounds/quickload.wav"),
            Self::Quitout => include_bytes!("../assets/sounds/quitout.wav"),
            Self::Failure => include_bytes!("../assets/sounds/failure.wav"),
        }
    }

    #[cfg_attr(not(target_os = "linux"), expect(dead_code))]
    fn file_name(self) -> &'static str {
        match self {
            Self::Quicksave => "quicksave.wav",
            Self::Quickload => "quickload.wav",
            Self::Quitout => "quitout.wav",
            Self::Failure => "failure.wav",
        }
    }
}

/// Plays a short sound: audible feedback in a fullscreen game, where Windows
/// holds notifications back. Returns at once. Sounds asked for close together
/// are all heard: one after the other on Windows, overlapping on Linux.
pub fn sound(sound: Sound) {
    #[cfg(windows)]
    {
        use std::sync::{OnceLock, mpsc::Sender};
        static QUEUE: OnceLock<Sender<(Sound, std::time::Instant)>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| play_in_turn(play_wav));
        let _ = queue.send((sound, std::time::Instant::now()));
    }
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || linux::play(sound));
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = sound;
}

/// A sound still waiting behind others after this long is dropped: by then it
/// would no longer be heard as the answer to its key press.
#[cfg(any(windows, test))]
const STALE: std::time::Duration = std::time::Duration::from_secs(2);

/// Starts a thread that plays what is sent to it, one sound after the other.
/// Windows' `PlaySound` has one voice for the whole process: a second sound
/// either cuts the first off or isn't played. Waiting in line here gives both
/// in full without holding up the sender.
#[cfg(any(windows, test))]
fn play_in_turn(
    mut play: impl FnMut(Sound) + Send + 'static,
) -> std::sync::mpsc::Sender<(Sound, std::time::Instant)> {
    let (sender, receiver) = std::sync::mpsc::channel::<(Sound, std::time::Instant)>();
    std::thread::spawn(move || {
        for (sound, asked) in receiver {
            if asked.elapsed() < STALE {
                play(sound);
            }
        }
    });
    sender
}

/// Plays the sound from memory and returns when it has finished.
#[cfg(windows)]
fn play_wav(sound: Sound) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    // SAFETY: with SND_MEMORY the first argument points to a whole WAV file
    // in memory, here a static one, and SND_SYNC returns only once it has
    // been played. No module handle is needed without SND_RESOURCE.
    unsafe {
        PlaySoundW(
            sound.wav().as_ptr().cast(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_SYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Sound;
    use std::{
        path::PathBuf,
        process::{Command, Stdio},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    /// Programs that play a WAV file, with the arguments that come before
    /// its path. Tried in this order: `paplay` reaches both PulseAudio and
    /// PipeWire, `pw-play` PipeWire alone, `canberra-gtk-play` is what played
    /// the sounds before the app had its own, and `aplay` is plain ALSA.
    const PLAYERS: [(&str, &[&str]); 4] = [
        ("paplay", &[]),
        ("pw-play", &[]),
        ("canberra-gtk-play", &["-f"]),
        ("aplay", &["-q"]),
    ];
    /// The first of [`PLAYERS`] that has worked, so the ones before it aren't
    /// tried again for every sound.
    static PLAYER: AtomicUsize = AtomicUsize::new(0);

    /// Plays the sound and returns when it has finished, or when no player
    /// could play it.
    pub fn play(sound: Sound) {
        let Some(path) = file(sound) else { return };
        for (index, (program, args)) in PLAYERS
            .iter()
            .enumerate()
            .skip(PLAYER.load(Ordering::Relaxed))
        {
            let played = Command::new(program)
                .args(*args)
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if played {
                PLAYER.store(index, Ordering::Relaxed);
                return;
            }
        }
    }

    /// The sound as a file in the user's cache directory, for the players to
    /// read. Written again whenever it's missing or differs, as after an
    /// update that changes the sounds.
    fn file(sound: Sound) -> Option<PathBuf> {
        // One at a time, so a player never reads a file another thread is
        // still writing.
        static WRITING: Mutex<()> = Mutex::new(());
        let _writing = WRITING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = directories::BaseDirs::new()?
            .cache_dir()
            .join("soft-souls")
            .join("sounds");
        let path = dir.join(sound.file_name());
        if std::fs::read(&path).ok().as_deref() != Some(sound.wav()) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&path, sound.wav()).ok()?;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    const RATE: u32 = 44_100;

    /// The samples of a sound, after checking it is the plain WAV file every
    /// player reads: one `fmt ` and one `data` chunk, 16-bit mono PCM.
    fn samples(sound: Sound) -> Vec<i16> {
        let wav = sound.wav();
        let u32_at = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap());
        let u16_at = |at: usize| u16::from_le_bytes(wav[at..at + 2].try_into().unwrap());
        assert_eq!(&wav[0..4], b"RIFF", "{sound:?}");
        assert_eq!(u32_at(4) as usize, wav.len() - 8, "{sound:?}");
        assert_eq!(&wav[8..16], b"WAVEfmt ", "{sound:?}");
        assert_eq!(u32_at(16), 16, "{sound:?}: fmt chunk size");
        assert_eq!(u16_at(20), 1, "{sound:?}: PCM");
        assert_eq!(u16_at(22), 1, "{sound:?}: mono");
        assert_eq!(u32_at(24), RATE, "{sound:?}: sample rate");
        assert_eq!(u32_at(28), RATE * 2, "{sound:?}: bytes per second");
        assert_eq!(u16_at(32), 2, "{sound:?}: bytes per sample");
        assert_eq!(u16_at(34), 16, "{sound:?}: bits per sample");
        assert_eq!(&wav[36..40], b"data", "{sound:?}");
        assert_eq!(u32_at(40) as usize, wav.len() - 44, "{sound:?}");
        wav[44..]
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    }

    /// How often the wave crosses zero, per second: rises and falls with
    /// the pitch.
    fn crossings(samples: &[i16]) -> f64 {
        let count = samples
            .windows(2)
            .filter(|pair| (pair[0] < 0) != (pair[1] < 0))
            .count();
        count as f64 * f64::from(RATE) / samples.len() as f64
    }

    #[test]
    fn sounds_are_short_quiet_and_free_of_clicks() {
        for sound in Sound::ALL {
            let samples = samples(sound);
            let seconds = samples.len() as f64 / f64::from(RATE);
            assert!((0.15..0.35).contains(&seconds), "{sound:?}: {seconds} s");
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            let peak = f64::from(peak) / f64::from(i16::MAX);
            assert!((0.15..=0.3).contains(&peak), "{sound:?}: peak {peak}");
            // Starting or ending away from silence is heard as a click.
            for edge in [samples[0], *samples.last().unwrap()] {
                assert!(edge.unsigned_abs() < 100, "{sound:?}: edge {edge}");
            }
        }
    }

    #[test]
    fn sounds_differ_in_shape() {
        let [save, load, quitout, failure] = Sound::ALL.map(|sound| {
            let samples = samples(sound);
            let third = samples.len() / 3;
            (
                crossings(&samples[..third]),
                crossings(&samples[samples.len() - third..]),
            )
        });
        // Quicksave goes up; quickload and quitout come down.
        assert!(save.1 > save.0 * 1.3, "{save:?}");
        assert!(load.1 < load.0 / 1.5, "{load:?}");
        assert!(quitout.1 < quitout.0 / 1.3, "{quitout:?}");
        // Quitout starts well below where the other two do.
        assert!(quitout.0 < save.0 / 1.2 && quitout.0 < load.0 / 1.5);
        // The failure stays on one pitch.
        let ratio = failure.1 / failure.0;
        assert!((0.9..1.1).contains(&ratio), "{failure:?}");
    }

    #[test]
    fn sounds_in_quick_succession_all_play_without_holding_up_the_sender() {
        let played = Arc::new(Mutex::new(Vec::new()));
        let record = played.clone();
        let queue = play_in_turn(move |sound| {
            std::thread::sleep(Duration::from_millis(150));
            record.lock().unwrap().push(sound);
        });
        let start = Instant::now();
        for sound in Sound::ALL {
            queue.send((sound, Instant::now())).unwrap();
        }
        // Not timing-sensitive in the failing direction: a slow machine only
        // makes the 600 ms of "playing" longer.
        assert!(start.elapsed() < Duration::from_millis(150));
        // One that has waited too long is skipped.
        queue
            .send((Sound::Failure, Instant::now().checked_sub(STALE).unwrap()))
            .unwrap();
        queue.send((Sound::Quitout, Instant::now())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while played.lock().unwrap().len() < 5 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut expected = Sound::ALL.to_vec();
        expected.push(Sound::Quitout);
        assert_eq!(*played.lock().unwrap(), expected);
    }
}
