//! The time port: where the engine learns what time it is.
//!
//! The engine never reads the system time itself. A [`Clock`] is handed to a
//! `Repository`, so production code uses [`SystemClock`] while tests pin the
//! time with a [`FixedClock`] and get reproducible changeset ids.

use std::fmt::Debug;
use std::time::{SystemTime, UNIX_EPOCH};

/// A source of wall-clock time.
pub trait Clock: Send + Sync + Debug {
    /// Milliseconds elapsed since the Unix epoch.
    fn now_millis(&self) -> u64;
}

/// The operating system's clock.
///
/// A reading from before the epoch is reported as 0, and one too large for a
/// `u64` is reported as `u64::MAX`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_millis(&self) -> u64 {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX)
    }
}

/// A clock stuck at one instant, given in milliseconds since the Unix epoch.
///
/// ```
/// use graftwood_core::{Clock, FixedClock};
///
/// assert_eq!(FixedClock(42).now_millis(), 42);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedClock(pub u64);

impl Clock for FixedClock {
    fn now_millis(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod test;
