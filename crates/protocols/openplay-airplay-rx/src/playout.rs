//! When to show each frame, so a mirrored screen moves evenly.
//!
//! The server hands frames out the moment they are decrypted. Shown like
//! that, the picture moves at the pace the network delivered it: a frame
//! that was 12 ms late and the next that was on time are 4 ms apart on a
//! 60 Hz screen and the motion stutters. Shown strictly on the sender's
//! clock (UxPlay's `sync=true`), the picture is even but every late frame
//! adds delay that never goes away.
//!
//! This module is the middle way, after the open-source AirPlay receiver for
//! Android by jqssun (`android-airplay-server`, GPL-3.0), whose mirroring is
//! smooth on real phones. That app does three things, and only the first two
//! are arithmetic that can live here:
//!
//! 1. **Start on a keyframe** (`VideoRenderer.feedFrame`): a decoder fed a
//!    frame whose reference it never saw shows garbage until the next
//!    keyframe, and an iPhone sends one only when it connects. [`KeyframeGate`].
//! 2. **Release each frame at a time made from its sender timestamp**
//!    (`VideoRenderer.drainOutput`, `releaseOutputBuffer(index, nanos)`), so
//!    the display shows it on the right refresh. That app anchors on the
//!    first frame; its audio path (`timeline_buffer.h`, `DelayTracker`) does
//!    better, measuring how late packets arrive against the quickest one seen
//!    and holding back only by that much. [`ReleaseClock`] does the same for
//!    video: the hold is a percentile of the recent lateness, never more than
//!    the limit the caller gives, and a frame that is late anyway is shown at
//!    once and never queued behind its slot.
//! 3. A hardware decoder asked for low latency, drawing straight to a
//!    surface. That is the platform's part (`MediaCodec` on Android).
//!
//! Nothing here reads a clock or sleeps: the caller passes its monotonic
//! time, so every rule is tested with exact numbers.

/// Lets frames through only from a keyframe on.
#[derive(Debug, Default)]
pub struct KeyframeGate {
    open: bool,
}

impl KeyframeGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this frame goes to the decoder. `keyframe`: the frame carries
    /// SPS and PPS (`VideoSink::frame`).
    pub fn admit(&mut self, keyframe: bool) -> bool {
        self.open |= keyframe;
        self.open
    }

    /// The decoder was restarted, or the stream ended: wait for a keyframe again.
    pub fn reset(&mut self) {
        self.open = false;
    }
}

/// A jump this large between the sender's clock and ours is not jitter: the
/// sender's clock was set, or the stream paused and came back. Start over.
/// (`MAX_GAP_NS` in the Android app's `timeline_buffer.h`.)
const DISCONTINUITY_NS: i128 = 750_000_000;
/// How many recent frames the hold is measured over: two seconds at 60 a second.
const WINDOW: usize = 120;
/// The hold covers this share of recent frames; the rest are shown late.
/// With a real iPhone on home Wi-Fi (25 December 2026) 90 left one frame in
/// six late, which the eye sees.
const PERCENTILE: usize = 97;
/// The hold rises at once when the link gets worse and falls by 1/64 of the
/// difference each frame when it calms: a hold that jumps down would itself
/// be a stutter.
const FALL_SHIFT: u32 = 6;
/// The quickest transit seen moves up by 1/256 of the difference each frame,
/// so clock drift and one freak quick frame are forgotten in a few seconds.
/// (`FORGET_SHIFT` in `timeline_buffer.h`.)
const CREEP_SHIFT: u32 = 8;

/// What [`ReleaseClock::release_at`] decided for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    /// Show the frame at this time on the caller's monotonic clock; never
    /// before `now`.
    pub at_ns: u64,
    /// The frame missed its slot and is shown at once.
    pub late: bool,
}

/// Maps sender timestamps to times on the caller's clock.
#[derive(Debug)]
pub struct ReleaseClock {
    max_hold_ns: u64,
    /// The smallest `now - sender time` seen: the quickest trip.
    base: Option<i128>,
    /// How much later than the quickest each recent frame arrived.
    lateness: [u32; WINDOW],
    filled: usize,
    next: usize,
    hold_ns: u64,
}

impl ReleaseClock {
    /// `max_hold_ns`: the most delay this may add for evenness. Zero shows
    /// every frame on arrival.
    pub fn new(max_hold_ns: u64) -> Self {
        Self {
            max_hold_ns,
            base: None,
            lateness: [0; WINDOW],
            filled: 0,
            next: 0,
            hold_ns: 0,
        }
    }

    /// Forget everything (decoder restarted, stream paused or ended).
    pub fn reset(&mut self) {
        *self = Self::new(self.max_hold_ns);
    }

    /// The delay now added for evenness.
    pub fn hold_ns(&self) -> u64 {
        self.hold_ns
    }

    /// When to show a frame stamped `sender_ns` by the sender that is ready
    /// at `now_ns` on our monotonic clock.
    pub fn release_at(&mut self, sender_ns: u64, now_ns: u64) -> Release {
        let on_arrival = Release {
            at_ns: now_ns,
            late: false,
        };
        // 0: the sender's clock is not set yet.
        if sender_ns == 0 || self.max_hold_ns == 0 {
            self.reset();
            return on_arrival;
        }
        let transit = i128::from(now_ns) - i128::from(sender_ns);
        let base = match self.base {
            Some(b) if (transit - b).abs() <= DISCONTINUITY_NS => {
                if transit < b {
                    transit
                } else {
                    b + ((transit - b) >> CREEP_SHIFT)
                }
            }
            _ => {
                self.reset();
                self.base = Some(transit);
                return on_arrival;
            }
        };
        self.base = Some(base);

        // Decide with the hold measured before this frame, then count it.
        let hold = self.hold_ns;
        let late_by = u64::try_from(transit - base).unwrap_or(0);
        self.note(late_by);
        if late_by < hold {
            Release {
                at_ns: now_ns.saturating_add(hold - late_by),
                late: false,
            }
        } else {
            Release {
                at_ns: now_ns,
                late: late_by > hold,
            }
        }
    }

    fn note(&mut self, late_by: u64) {
        self.lateness[self.next] = late_by.min(u64::from(u32::MAX)) as u32;
        self.next = (self.next + 1) % WINDOW;
        self.filled = (self.filled + 1).min(WINDOW);
        let mut sorted = self.lateness;
        let seen = &mut sorted[..self.filled];
        seen.sort_unstable();
        let at = (seen.len() * PERCENTILE / 100).min(seen.len() - 1);
        let target = u64::from(seen[at]).min(self.max_hold_ns);
        self.hold_ns = if target >= self.hold_ns {
            target
        } else {
            self.hold_ns - ((self.hold_ns - target) >> FALL_SHIFT).max(1)
        };
    }
}

/// What the picture did over the last full second, for the stats overlay and
/// for measuring "smooth" instead of judging it by eye.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pacing {
    /// Frames shown in the last full second.
    pub fps: u32,
    /// Bits received in the last full second.
    pub bits_per_second: u64,
    /// Standard deviation of the time between shown frames, in microseconds.
    /// A steady 60 frames a second gives 0; network pace gives thousands.
    pub jitter_us: u64,
    /// Frames that missed their slot, since the start.
    pub late: u64,
    /// Frames thrown away (before a keyframe, or the decoder was full), since
    /// the start.
    pub dropped: u64,
}

/// Counts for [`Pacing`]. The caller passes its monotonic time.
#[derive(Debug, Default)]
pub struct PacingStats {
    second_started_ns: Option<u64>,
    frames: u32,
    bytes: u64,
    last_shown_ns: Option<u64>,
    /// Running sums of the gaps between shown frames, in microseconds.
    gaps: u64,
    gap_sum: u128,
    gap_squares: u128,
    late: u64,
    dropped: u64,
    last: Pacing,
}

impl PacingStats {
    pub fn new() -> Self {
        Self::default()
    }

    /// A frame of `bytes` arrived from the network.
    pub fn received(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes as u64);
    }

    /// A frame was dropped.
    pub fn dropped(&mut self) {
        self.dropped += 1;
    }

    /// A frame is shown at `at_ns` (the time given to the display).
    pub fn shown(&mut self, at_ns: u64, late: bool) {
        let started = *self.second_started_ns.get_or_insert(at_ns);
        if at_ns.saturating_sub(started) >= 1_000_000_000 {
            self.roll(at_ns);
        }
        self.frames += 1;
        self.late += u64::from(late);
        if let Some(prev) = self.last_shown_ns {
            let gap = u128::from(at_ns.saturating_sub(prev) / 1_000);
            self.gaps += 1;
            self.gap_sum += gap;
            self.gap_squares += gap * gap;
        }
        self.last_shown_ns = Some(at_ns);
    }

    fn roll(&mut self, now_ns: u64) {
        let jitter_us = if self.gaps < 2 {
            0
        } else {
            let n = u128::from(self.gaps);
            // Variance times n squared, in whole numbers.
            let v = (n * self.gap_squares).saturating_sub(self.gap_sum * self.gap_sum);
            ((v as f64).sqrt() / n as f64) as u64
        };
        self.last = Pacing {
            fps: self.frames,
            bits_per_second: self.bytes.saturating_mul(8),
            jitter_us,
            late: self.late,
            dropped: self.dropped,
        };
        self.second_started_ns = Some(now_ns);
        self.frames = 0;
        self.bytes = 0;
        self.gaps = 0;
        self.gap_sum = 0;
        self.gap_squares = 0;
    }

    /// The last full second; `late` and `dropped` are current.
    pub fn snapshot(&self) -> Pacing {
        Pacing {
            late: self.late,
            dropped: self.dropped,
            ..self.last
        }
    }

    /// The stream ended: the next one starts from nothing.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    /// One frame at 60 a second.
    const FRAME: u64 = 16_666_667;
    /// The sender's clock is far from ours, as a real one is.
    const SENDER_EPOCH: u64 = 3_900_000_000 * 1_000_000_000;

    #[test]
    fn gate_waits_for_a_keyframe_and_again_after_a_reset() {
        let mut g = KeyframeGate::new();
        assert!(!g.admit(false));
        assert!(!g.admit(false));
        assert!(g.admit(true));
        assert!(g.admit(false));
        g.reset();
        assert!(!g.admit(false));
        assert!(g.admit(true));
    }

    /// Frames stamped evenly but delivered with jitter (transit 5 ms, plus
    /// `extra[i]`): returns the times they are shown.
    fn run(clock: &mut ReleaseClock, extra_ms: &[u64]) -> Vec<Release> {
        extra_ms
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let sent = SENDER_EPOCH + i as u64 * FRAME;
                let arrives = 1_000 * MS + i as u64 * FRAME + 5 * MS + e * MS;
                clock.release_at(sent, arrives)
            })
            .collect()
    }

    fn gaps(shown: &[Release]) -> Vec<i64> {
        shown
            .windows(2)
            .map(|w| w[1].at_ns as i64 - w[0].at_ns as i64)
            .collect()
    }

    #[test]
    fn steady_arrival_is_shown_on_arrival_with_no_hold() {
        let mut c = ReleaseClock::new(50 * MS);
        let shown = run(&mut c, &[0; 200]);
        assert_eq!(c.hold_ns(), 0);
        assert!(shown.iter().all(|r| !r.late));
        assert!(gaps(&shown).iter().all(|g| *g == FRAME as i64));
    }

    #[test]
    fn jittery_arrival_is_shown_evenly_once_the_hold_is_learned() {
        // Every third frame 6 ms late, the others up to 2 ms: arrival gaps
        // swing between about 10 and 23 ms.
        let extra: Vec<u64> = (0..600).map(|i| [0, 2, 6][i % 3]).collect();
        let mut c = ReleaseClock::new(50 * MS);
        let shown = run(&mut c, &extra);
        // The hold settles on the top of the lateness: 6 ms,
        // less the little the base has crept up.
        assert!(
            (5_900_000..=6 * MS).contains(&c.hold_ns()),
            "hold {}",
            c.hold_ns()
        );
        // After the first window every frame is on its slot, evenly spaced.
        // The base creeps up by a 256th of the lateness, a few microseconds
        // a frame at most.
        let settled = &shown[WINDOW..];
        assert!(settled.iter().all(|r| !r.late));
        for g in gaps(settled) {
            assert!((g - FRAME as i64).abs() < 50_000, "gap {g} ns");
        }
        // On arrival the same frames would be 6 ms off, over a hundred times more.
    }

    #[test]
    fn the_hold_never_passes_the_limit_and_a_late_frame_is_never_queued() {
        let extra: Vec<u64> = (0..400).map(|i| if i % 2 == 0 { 0 } else { 80 }).collect();
        let mut c = ReleaseClock::new(20 * MS);
        let shown = run(&mut c, &extra);
        assert_eq!(c.hold_ns(), 20 * MS);
        for (i, r) in shown.iter().enumerate().skip(WINDOW) {
            let arrives = 1_000 * MS + i as u64 * FRAME + 5 * MS + extra[i] * MS;
            assert!(r.at_ns >= arrives, "never before it exists");
            assert!(r.at_ns <= arrives + 20 * MS, "never held past the limit");
            // 80 ms late with a 20 ms hold: shown at once, and counted.
            assert_eq!(r.late, extra[i] == 80);
            if r.late {
                assert_eq!(r.at_ns, arrives);
            }
        }
    }

    #[test]
    fn a_calmed_link_sheds_the_hold() {
        let mut extra: Vec<u64> = (0..300).map(|i| [0, 9][i % 2]).collect();
        extra.extend([0; 300]);
        let mut c = ReleaseClock::new(50 * MS);
        let _ = run(&mut c, &extra[..300]);
        assert!(c.hold_ns() >= 8 * MS);
        let mut c2 = ReleaseClock::new(50 * MS);
        let _ = run(&mut c2, &extra);
        assert!(c2.hold_ns() < MS, "hold {} ns", c2.hold_ns());
    }

    #[test]
    fn zero_limit_and_unset_sender_clock_show_on_arrival() {
        let mut c = ReleaseClock::new(0);
        let r = c.release_at(SENDER_EPOCH, 77);
        assert_eq!(
            r,
            Release {
                at_ns: 77,
                late: false
            }
        );
        let mut c = ReleaseClock::new(50 * MS);
        let r = c.release_at(0, 99);
        assert_eq!(
            r,
            Release {
                at_ns: 99,
                late: false
            }
        );
    }

    #[test]
    fn a_clock_step_starts_over_instead_of_holding_for_seconds() {
        let mut c = ReleaseClock::new(50 * MS);
        let _ = run(&mut c, &[0, 3, 0, 3, 0, 3, 0, 3]);
        assert!(c.hold_ns() > 0);
        // The sender's clock jumps an hour back, then an hour forward.
        for sender in [SENDER_EPOCH - 3_600_000 * MS, SENDER_EPOCH + 3_600_000 * MS] {
            let now = 5_000 * MS;
            let r = c.release_at(sender, now);
            assert_eq!(
                r,
                Release {
                    at_ns: now,
                    late: false
                }
            );
            assert_eq!(c.hold_ns(), 0);
        }
    }

    #[test]
    fn any_timestamps_are_safe() {
        // A sender chooses the timestamp: no value may panic or give a time
        // before now or further ahead than the limit.
        let mut c = ReleaseClock::new(50 * MS);
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for i in 0..50_000u64 {
            let sender = match i % 4 {
                0 => next(),
                1 => u64::MAX - (next() % 1000),
                2 => next() % 1000,
                _ => SENDER_EPOCH + i * FRAME,
            };
            let now = match i % 3 {
                0 => next(),
                1 => u64::MAX,
                _ => i * FRAME,
            };
            let r = c.release_at(sender, now);
            assert!(r.at_ns >= now);
            assert!(r.at_ns - now <= 50 * MS);
        }
    }

    #[test]
    fn pacing_counts_a_second_and_measures_evenness() {
        let mut even = PacingStats::new();
        let mut uneven = PacingStats::new();
        for i in 0..=120u64 {
            even.received(1000);
            even.shown(i * FRAME, false);
            uneven.received(1000);
            // Alternating 10 ms and 23.3 ms apart.
            uneven.shown(i * FRAME + (i % 2) * 6_666_667, i % 2 == 1);
        }
        uneven.dropped();
        let e = even.snapshot();
        assert_eq!(e.fps, 60);
        assert_eq!(e.bits_per_second, 60 * 8000);
        assert!(e.jitter_us <= 1, "jitter {}", e.jitter_us);
        assert_eq!((e.late, e.dropped), (0, 0));
        let u = uneven.snapshot();
        assert_eq!(u.fps, 60);
        assert!(
            (6_000..7_000).contains(&u.jitter_us),
            "jitter {}",
            u.jitter_us
        );
        assert_eq!((u.late, u.dropped), (60, 1));
        uneven.reset();
        assert_eq!(uneven.snapshot(), Pacing::default());
    }
}
