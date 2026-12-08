//! The current time, behind a seam so tests can fix it and move it forward.

use chrono::{DateTime, Duration, Utc};
use std::sync::{Arc, Mutex};

/// Where [`crate::Context::now`] gets the time.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// The real time.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// A clock that stands still until moved forward. Clones share the time,
/// so a test can keep one and advance the clock of every context built
/// with another.
#[derive(Debug, Clone)]
pub struct TestClock(Arc<Mutex<DateTime<Utc>>>);

impl TestClock {
    pub fn at(now: DateTime<Utc>) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clock_stands_still_until_advanced_and_clones_share_it() {
        let start = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .to_utc();
        let clock = TestClock::at(start);
        let shared = clock.clone();
        assert_eq!(clock.now(), start);
        assert_eq!(clock.now(), start);

        shared.advance(Duration::days(31));
        assert_eq!(clock.now(), start + Duration::days(31));
    }
}
