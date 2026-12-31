//! Plays the quick-action sounds, to hear them outside a game:
//!
//!     cargo run -p saveui --example sounds            # each, a second apart
//!     cargo run -p saveui --example sounds -- burst   # all four at once
//!
//! Prints how long each call took: playing must not hold up the caller.

use saveui::notify::{self, Sound};
use std::time::{Duration, Instant};

fn main() {
    let burst = std::env::args().nth(1).as_deref() == Some("burst");
    let sounds = [
        ("quicksave", Sound::Quicksave),
        ("quickload", Sound::Quickload),
        ("quitout", Sound::Quitout),
        ("failure", Sound::Failure),
    ];
    for (name, sound) in sounds {
        let start = Instant::now();
        notify::sound(sound);
        println!("{name}: call returned after {:?}", start.elapsed());
        if !burst {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    // The sounds play on other threads; give the last of them time to end.
    std::thread::sleep(Duration::from_millis(2500));
}
