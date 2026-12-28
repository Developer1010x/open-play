//! The realtime-factor watchdog. RTF is decode seconds per audio second; above
//! 1.0 the queue only grows. Pure logic: the caller measures the times and acts
//! on the [`Verdict`] (design note, section 8, "Self-protection").

use crate::SAMPLE_RATE;
use std::collections::VecDeque;
use std::time::Duration;

/// What the engine thread should do after a decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Keep going.
    Ok,
    /// Too slow: drop the oldest queued audio.
    DropOldest,
    /// Too slow for too long: switch captions off with a message. Never
    /// silently degrade the cast.
    SwitchOff,
}

/// Judges the realtime factor over the last decodes and answers with a [`Verdict`].
pub struct RtfWatchdog {
    window: usize,
    limit: f64,
    sustain: usize,
    samples: VecDeque<(f64, f64)>,
    over: usize,
}

impl RtfWatchdog {
    /// Judges the RTF over the last `window` decodes (at least 1). Above
    /// `limit`, each decode answers [`Verdict::DropOldest`]; after `sustain`
    /// such decodes in a row it answers [`Verdict::SwitchOff`]. Nothing is
    /// judged until `window` decodes have been seen.
    pub fn new(window: usize, limit: f64, sustain: usize) -> Self {
        Self {
            window: window.max(1),
            limit,
            sustain: sustain.max(1),
            samples: VecDeque::new(),
            over: 0,
        }
    }

    /// Records one decode: how long it took and how many samples it covered.
    pub fn record(&mut self, decode: Duration, audio_samples: usize) -> Verdict {
        let audio = audio_samples as f64 / SAMPLE_RATE as f64;
        self.samples.push_back((decode.as_secs_f64(), audio));
        if self.samples.len() > self.window {
            self.samples.pop_front();
        }
        if self.samples.len() < self.window {
            return Verdict::Ok;
        }
        if self.rtf().is_some_and(|r| r > self.limit) {
            self.over += 1;
            if self.over >= self.sustain {
                Verdict::SwitchOff
            } else {
                Verdict::DropOldest
            }
        } else {
            self.over = 0;
            Verdict::Ok
        }
    }

    /// The current rolling RTF, or `None` with no audio recorded.
    pub fn rtf(&self) -> Option<f64> {
        let (d, a) = self
            .samples
            .iter()
            .fold((0.0, 0.0), |(d, a), (sd, sa)| (d + sd, a + sa));
        (a > 0.0).then_some(d / a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_SEC: usize = SAMPLE_RATE;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn fast_engine_is_never_flagged() {
        let mut w = RtfWatchdog::new(3, 1.0, 2);
        for _ in 0..20 {
            assert_eq!(w.record(secs(0.3), ONE_SEC), Verdict::Ok);
        }
    }

    #[test]
    fn slow_engine_drops_then_switches_off() {
        let mut w = RtfWatchdog::new(2, 1.0, 3);
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::Ok); // window not full
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::DropOldest);
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::DropOldest);
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::SwitchOff);
    }

    #[test]
    fn recovery_resets_the_streak() {
        let mut w = RtfWatchdog::new(1, 1.0, 2);
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::DropOldest);
        assert_eq!(w.record(secs(0.1), ONE_SEC), Verdict::Ok);
        assert_eq!(w.record(secs(2.0), ONE_SEC), Verdict::DropOldest);
    }

    #[test]
    fn rtf_is_weighted_by_audio_length() {
        let mut w = RtfWatchdog::new(2, 1.0, 1);
        w.record(secs(3.0), 3 * ONE_SEC); // rtf 1.0
        w.record(secs(1.0), ONE_SEC); // rtf 1.0
        assert!((w.rtf().unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn zero_audio_has_no_rtf() {
        let mut w = RtfWatchdog::new(1, 1.0, 1);
        assert_eq!(w.record(secs(5.0), 0), Verdict::Ok);
        assert!(w.rtf().is_none());
    }
}
