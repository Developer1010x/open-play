//! Counts how often something happens in a second.

use std::time::{Duration, Instant};

pub(crate) struct Rate {
    most: u32,
    since: Instant,
    count: u32,
}

impl Rate {
    pub(crate) fn new(most: u32, now: Instant) -> Self {
        Self {
            most,
            since: now,
            count: 0,
        }
    }

    /// Counts one. The time until the next second begins, if this one is full.
    pub(crate) fn over(&mut self, now: Instant) -> Option<Duration> {
        let second = Duration::from_secs(1);
        let gone = now.saturating_duration_since(self.since);
        if gone >= second {
            self.since = now;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        (self.count > self.most).then(|| second.saturating_sub(gone))
    }
}
