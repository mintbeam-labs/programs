//! The keeper machine's own clock, in Unix milliseconds. Only demand answers are judged by
//! it, because the web app stamps them with its wall clock; every on-chain rule keeps using
//! the chain clock ([`crate::chain::ChainClock`]).

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub trait WallClock {
    /// Example: `let now_ms = clock.unix_ms();`
    fn unix_ms(&self) -> i64;
}

/// The operating system's clock. A clock set before 1970 reads 0, which no fresh demand
/// answer matches, so opening stays closed.
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn unix_ms(&self) -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
    }
}

/// A wall clock the test sets and moves. A named fake: no system time.
pub struct SteppedWallClock(Cell<i64>);

impl SteppedWallClock {
    /// Example: `let clock = SteppedWallClock::at(1_796_760_000_000);`
    pub fn at(unix_ms: i64) -> Self {
        SteppedWallClock(Cell::new(unix_ms))
    }

    /// Example: `clock.advance(15_000);`
    pub fn advance(&self, millis: i64) {
        self.0.set(self.0.get() + millis);
    }
}

impl WallClock for SteppedWallClock {
    fn unix_ms(&self) -> i64 {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_clock_reads_milliseconds_after_2026() {
        let jan_2026_ms = 1_767_225_600_000;
        assert!(SystemWallClock.unix_ms() > jan_2026_ms);
    }

    #[test]
    fn the_stepped_clock_moves_only_when_told() {
        let clock = SteppedWallClock::at(1_000);
        assert_eq!(clock.unix_ms(), 1_000);
        clock.advance(15_000);
        assert_eq!(clock.unix_ms(), 16_000);
    }
}
