//! Time as the connections see it.

use std::time::Duration;

use smoltcp::time::Instant;

/// The longest that smoltcp waits before it sends a lost packet again.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// A timer that is this late did not wait for the processor. The computer was
/// asleep.
const LATE: Duration = Duration::from_secs(1);

/// It stands still while the tunnel is down and while the computer sleeps, so
/// that a connection does not run out of patience in that time.
pub(crate) struct Clock {
    now: Instant,
    read: std::time::Instant,
    /// When the next timer goes off. Without a timer, nobody looks at the time.
    expected: Option<Duration>,
    paused: bool,
}

impl Clock {
    pub(crate) fn new() -> Self {
        Self {
            now: Instant::ZERO,
            read: std::time::Instant::now(),
            expected: None,
            paused: false,
        }
    }

    /// The time of the last [`Clock::advance`].
    pub(crate) fn now(&self) -> Instant {
        self.now
    }

    pub(crate) fn advance(&mut self) -> Instant {
        let read = std::time::Instant::now();
        let mut passed = read - self.read;
        self.read = read;
        if let Some(expected) = self.expected {
            passed = passed.min(expected + LATE);
        }
        if !self.paused {
            self.now += passed.into();
        }
        self.now
    }

    /// Lets time pass at once, as far as it may.
    #[cfg(test)]
    pub(crate) fn skip(&mut self, time: Duration) {
        if !self.paused {
            self.now += time.into();
        }
    }

    pub(crate) fn expect(&mut self, next: Option<smoltcp::time::Duration>) {
        self.expected = next.map(Into::into);
    }

    pub(crate) fn pause(&mut self) {
        self.advance();
        self.paused = true;
    }

    /// Jumps ahead, so that the timers of all lost packets go off now. Returns
    /// how far, or `None` when it was not paused.
    pub(crate) fn resume(&mut self) -> Option<smoltcp::time::Duration> {
        if !self.paused {
            return None;
        }
        self.advance();
        self.paused = false;
        self.now += LONGEST_WAIT.into();
        Some(LONGEST_WAIT.into())
    }
}
