//! The current time, behind a seam so tests can fix it and move it forward.

use chrono::{DateTime, Utc};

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
