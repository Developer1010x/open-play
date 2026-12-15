//! A sliding window of recent times, on the caller's clock.

use std::collections::VecDeque;

use crate::input::Millis;

#[derive(Debug, Default)]
pub(crate) struct Window {
    times: VecDeque<Millis>,
}

impl Window {
    fn prune(&mut self, now: Millis, window_ms: u64) {
        while self
            .times
            .front()
            .is_some_and(|t| now.since(*t) >= window_ms)
        {
            self.times.pop_front();
        }
    }

    /// Whether one more would fit. Does not count it.
    pub(crate) fn has_room(&mut self, now: Millis, window_ms: u64, max: usize) -> bool {
        self.prune(now, window_ms);
        self.times.len() < max
    }

    pub(crate) fn record(&mut self, now: Millis) {
        self.times.push_back(now);
    }

    /// True when nothing is left in the window, so the entry can be removed.
    pub(crate) fn is_idle(&mut self, now: Millis, window_ms: u64) -> bool {
        self.prune(now, window_ms);
        self.times.is_empty()
    }
}
