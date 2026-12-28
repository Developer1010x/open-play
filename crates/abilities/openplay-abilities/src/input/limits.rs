//! Time, budgets and cool-downs for Shared Keyboard and Mouse.
//!
//! Nothing here reads a clock: every function is given `now`. Every limit in
//! this file can only refuse or end something. Nothing accepts or grants.

use std::collections::BTreeMap;

use crate::Ability;

/// Milliseconds on a clock the caller owns (tests use a fake one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Millis(pub u64);

impl Millis {
    /// Time passed since `earlier`; zero if the clock went backwards.
    pub fn since(self, earlier: Millis) -> u64 {
        self.0.saturating_sub(earlier.0)
    }

    /// This time plus `ms`, saturating.
    pub fn plus(self, ms: u64) -> Millis {
        Millis(self.0.saturating_add(ms))
    }
}

/// Timer settings. All of them end or release; none of them accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputConfig {
    /// Keys held and nothing heard for this long: release everything.
    pub watchdog_release_ms: u64,
    /// Nothing heard (not even a heartbeat) for this long: end the session.
    pub watchdog_end_ms: u64,
    /// No input event for this long: end the session and the grant.
    pub idle_end_ms: u64,
    /// Allowed but still starting (backend or indicator missing) for this
    /// long: end it. There is no such limit on a person's answer.
    pub start_timeout_ms: u64,
    /// Motion over its budget is dropped; this many windows in a row over
    /// budget end the session. Key and button floods end it at once.
    pub flood_windows: u32,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            watchdog_release_ms: 2_000,
            watchdog_end_ms: 10_000,
            idle_end_ms: 10 * 60 * 1000,
            start_timeout_ms: 60_000,
            flood_windows: 3,
        }
    }
}

/// Length of one rate-limit window.
pub const WINDOW_MS: u64 = 1_000;
/// Motion and scroll events accepted per window.
pub const MOTION_BUDGET: u32 = 1_000;
/// Key events (press or release) accepted per window.
pub const KEY_BUDGET: u32 = 200;
/// Button events (press or release) accepted per window.
pub const BUTTON_BUDGET: u32 = 100;
/// Motion is merged and handed on at most this often.
pub const MOTION_TICK_MS: u64 = 8;
/// Largest single motion step, per axis, after clamping.
pub const MAX_MOTION_PER_EVENT: f64 = 500.0;
/// Largest merged motion step per tick, per axis.
pub const MAX_MOTION_PER_TICK: f64 = 1_000.0;
/// Largest single scroll step, per axis.
pub const MAX_SCROLL_PER_EVENT: f64 = 100.0;

#[derive(Clone, Copy)]
pub(crate) enum Class {
    Motion,
    Key,
    Button,
}

/// What counting one event decided.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Charge {
    Ok,
    /// Over budget: drop this event, keep the session.
    Drop,
    /// A flood: end the session.
    End,
}

/// Fixed-window counters, one per class.
pub(crate) struct Limiter {
    window_start: Millis,
    counts: [u32; 3],
    motion_over: bool,
    streak: u32,
    flood_windows: u32,
}

impl Limiter {
    pub(crate) fn new(now: Millis, flood_windows: u32) -> Self {
        Self {
            window_start: now,
            counts: [0; 3],
            motion_over: false,
            streak: 0,
            flood_windows,
        }
    }

    /// Counts one event. Motion over budget is dropped, and ends the session
    /// only after `flood_windows` windows in a row; keys and buttons over
    /// budget end it at once.
    pub(crate) fn charge(&mut self, class: Class, now: Millis) -> Charge {
        let gone = now.since(self.window_start);
        if gone >= WINDOW_MS {
            self.streak = if self.motion_over && gone < 2 * WINDOW_MS {
                self.streak + 1
            } else {
                0
            };
            self.motion_over = false;
            self.window_start = now;
            self.counts = [0; 3];
        }
        let (slot, budget) = match class {
            Class::Motion => (0, MOTION_BUDGET),
            Class::Key => (1, KEY_BUDGET),
            Class::Button => (2, BUTTON_BUDGET),
        };
        self.counts[slot] = self.counts[slot].saturating_add(1);
        if self.counts[slot] <= budget {
            return Charge::Ok;
        }
        match class {
            Class::Motion => {
                self.motion_over = true;
                if self.streak + 1 >= self.flood_windows {
                    Charge::End
                } else {
                    Charge::Drop
                }
            }
            _ => Charge::End,
        }
    }
}

impl std::fmt::Debug for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Limiter { .. }")
    }
}

/// First wait after a Deny or a take-back.
pub const COOLDOWN_BASE_MS: u64 = 5_000;
/// The wait never grows past this.
pub const COOLDOWN_MAX_MS: u64 = 60 * 60 * 1000;
/// Most devices remembered; the one whose wait ends soonest is dropped first.
const COOLDOWN_CAP: usize = 256;

struct Strike {
    strikes: u32,
    until: Millis,
}

/// Re-ask cool-down per (device, ability). It only refuses a new request;
/// the wait doubles with each strike.
#[derive(Default)]
pub struct Cooldowns {
    map: BTreeMap<(String, Ability), Strike>,
}

impl std::fmt::Debug for Cooldowns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cooldowns { .. }")
    }
}

impl Cooldowns {
    /// A Deny or a take-back happened.
    pub fn record(&mut self, device_id: &str, ability: Ability, now: Millis) {
        let key = (device_id.to_string(), ability);
        if !self.map.contains_key(&key) && self.map.len() >= COOLDOWN_CAP {
            if let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, s)| s.until)
                .map(|(k, _)| k.clone())
            {
                self.map.remove(&oldest);
            }
        }
        let entry = self.map.entry(key).or_insert(Strike {
            strikes: 0,
            until: now,
        });
        entry.strikes = entry.strikes.saturating_add(1);
        let shift = (entry.strikes - 1).min(32);
        let wait = COOLDOWN_BASE_MS
            .saturating_mul(1u64 << shift)
            .min(COOLDOWN_MAX_MS);
        entry.until = now.plus(wait);
    }

    /// Milliseconds still to wait, or `None` if the device may ask.
    pub fn remaining(&self, device_id: &str, ability: Ability, now: Millis) -> Option<u64> {
        let s = self.map.get(&(device_id.to_string(), ability))?;
        (now < s.until).then(|| s.until.since(now))
    }
}
