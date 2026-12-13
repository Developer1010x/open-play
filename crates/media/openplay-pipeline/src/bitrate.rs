//! Adaptive bitrate: the receiver's decision of what the sender should encode at.
//!
//! The receiver sees what the network did to the stream (packets lost, arrival
//! jitter) and the sender does not, so the receiver decides and tells the sender
//! with a `BitrateHint`. [`BitrateController`] is that decision, kept free of
//! GStreamer so it can be tested on plain numbers. The receiver feeds it one
//! [`NetworkSample`] every couple of seconds, read from `webrtcbin`'s
//! `inbound-rtp` stats by [`ReceiverPipeline::network_sample`].
//!
//! # Rules
//!
//! Each call to [`BitrateController::update`] looks at what changed since the
//! previous sample:
//!
//! - fewer than [`MIN_PACKETS`] packets in the interval says nothing (a still
//!   desktop sends almost nothing), so the sample is skipped and neither streak
//!   moves;
//! - **congested** = loss ≥ [`LOSS_BAD`] or jitter ≥ [`JITTER_BAD_MS`]. Two
//!   congested samples in a row step the target down to 70 %. Loss ≥
//!   [`LOSS_SEVERE`] steps down on a single sample;
//! - **clean** = loss < [`LOSS_CLEAN`] and jitter < [`JITTER_CLEAN_MS`].
//!   [`CLEAN_TO_STEP_UP`] clean samples in a row step the target up by 15 %;
//! - anything in between resets both streaks;
//! - the target stays within `[floor, max]`, where `max` is the negotiated
//!   `max_bitrate_kbps`;
//! - after a change, [`COOLDOWN_SAMPLES`] samples pass before the next one, and a
//!   change smaller than [`MIN_CHANGE_FRACTION`] of the current target is not
//!   sent at all.
//!
//! Down is fast and up is slow on purpose: overshooting a congested link costs
//! frozen video until the next keyframe, undershooting costs some sharpness.
//!
//! [`ReceiverPipeline::network_sample`]: crate::ReceiverPipeline::network_sample

/// Fewer packets than this in one interval is not enough to judge loss.
pub const MIN_PACKETS: u64 = 30;
/// Loss fraction at or above which an interval counts as congested.
pub const LOSS_BAD: f64 = 0.02;
/// Loss fraction at or above which one interval is enough to step down.
pub const LOSS_SEVERE: f64 = 0.10;
/// Loss fraction below which an interval counts as clean.
pub const LOSS_CLEAN: f64 = 0.005;
/// Jitter (ms) at or above which an interval counts as congested.
pub const JITTER_BAD_MS: f64 = 30.0;
/// Jitter (ms) below which an interval counts as clean.
pub const JITTER_CLEAN_MS: f64 = 15.0;
/// Congested samples in a row needed to step down (when loss is not severe).
pub const BAD_TO_STEP_DOWN: u32 = 2;
/// Clean samples in a row needed to step up.
pub const CLEAN_TO_STEP_UP: u32 = 5;
/// Samples that must pass after a change before the next one.
pub const COOLDOWN_SAMPLES: u32 = 2;
/// Smallest change worth telling the sender about, as a fraction of the target.
pub const MIN_CHANGE_FRACTION: f64 = 0.05;
/// Lowest target, unless the negotiated maximum is lower still.
pub const DEFAULT_FLOOR_KBPS: u32 = 500;

const STEP_DOWN: f64 = 0.7;
const STEP_UP: f64 = 1.15;

/// What the receiver saw of the incoming video, as `webrtcbin` reports it.
///
/// The counters are running totals since the stream began, exactly as in the
/// `inbound-rtp` stats; the controller takes the differences itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkSample {
    /// `packets-received`.
    pub packets_received: u64,
    /// `packets-lost`. Signed: duplicates can make it go down.
    pub packets_lost: i64,
    /// `jitter`, converted from seconds to milliseconds.
    pub jitter_ms: f64,
}

/// Why the target changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdaptReason {
    PacketLoss,
    /// Packet arrival jitter, the delay signal the receiver can measure.
    HighJitter,
    Recovery,
}

/// A new target for the sender's encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitrateTarget {
    pub kbps: u32,
    pub reason: AdaptReason,
}

/// Decides the sender's bitrate from network samples. See the module docs.
#[derive(Debug, Clone)]
pub struct BitrateController {
    max_kbps: u32,
    floor_kbps: u32,
    target_kbps: u32,
    previous: Option<NetworkSample>,
    bad_streak: u32,
    clean_streak: u32,
    cooldown: u32,
}

impl BitrateController {
    /// Starts at `max_kbps`, the negotiated maximum, which is what the sender is
    /// assumed to be encoding at.
    pub fn new(max_kbps: u32) -> Self {
        Self {
            max_kbps,
            floor_kbps: DEFAULT_FLOOR_KBPS.min(max_kbps),
            target_kbps: max_kbps,
            previous: None,
            bad_streak: 0,
            clean_streak: 0,
            cooldown: 0,
        }
    }

    /// Current target in kbps.
    pub fn target_kbps(&self) -> u32 {
        self.target_kbps
    }

    /// Takes one sample. Returns a new target only when it should be sent.
    pub fn update(&mut self, sample: NetworkSample) -> Option<BitrateTarget> {
        // The first sample only sets the baseline.
        let previous = self.previous.replace(sample)?;
        // Counts every sample, idle ones too, so the spacing is in time.
        let cooling = self.cooldown > 0;
        self.cooldown = self.cooldown.saturating_sub(1);

        let received = sample
            .packets_received
            .saturating_sub(previous.packets_received);
        let lost = sample
            .packets_lost
            .saturating_sub(previous.packets_lost)
            .max(0) as u64;
        let total = received + lost;
        if total < MIN_PACKETS {
            return None;
        }
        let loss = lost as f64 / total as f64;

        let severe = loss >= LOSS_SEVERE;
        let congested = loss >= LOSS_BAD || sample.jitter_ms >= JITTER_BAD_MS;
        let clean = loss < LOSS_CLEAN && sample.jitter_ms < JITTER_CLEAN_MS;

        if congested {
            self.bad_streak += 1;
            self.clean_streak = 0;
        } else if clean {
            self.clean_streak += 1;
            self.bad_streak = 0;
        } else {
            self.bad_streak = 0;
            self.clean_streak = 0;
        }

        if cooling {
            return None;
        }

        let (wanted, reason) = if severe || self.bad_streak >= BAD_TO_STEP_DOWN {
            let reason = if loss >= LOSS_BAD {
                AdaptReason::PacketLoss
            } else {
                AdaptReason::HighJitter
            };
            (self.target_kbps as f64 * STEP_DOWN, reason)
        } else if self.clean_streak >= CLEAN_TO_STEP_UP {
            (self.target_kbps as f64 * STEP_UP, AdaptReason::Recovery)
        } else {
            return None;
        };

        let next = (wanted.round() as u32).clamp(self.floor_kbps, self.max_kbps);
        let change = next.abs_diff(self.target_kbps) as f64;
        if change < self.target_kbps as f64 * MIN_CHANGE_FRACTION || change == 0.0 {
            return None;
        }

        self.target_kbps = next;
        self.bad_streak = 0;
        self.clean_streak = 0;
        self.cooldown = COOLDOWN_SAMPLES;
        Some(BitrateTarget { kbps: next, reason })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds intervals of `packets` packets with `lost` of them lost.
    struct Feed {
        controller: BitrateController,
        received: u64,
        lost: i64,
    }

    impl Feed {
        fn new(max: u32) -> Self {
            let mut controller = BitrateController::new(max);
            assert_eq!(controller.update(sample(0, 0, 1.0)), None, "first sample");
            Self {
                controller,
                received: 0,
                lost: 0,
            }
        }

        fn interval(&mut self, packets: u64, lost: u64, jitter_ms: f64) -> Option<BitrateTarget> {
            self.received += packets - lost;
            self.lost += lost as i64;
            self.controller
                .update(sample(self.received, self.lost, jitter_ms))
        }

        fn clean(&mut self) -> Option<BitrateTarget> {
            self.interval(500, 0, 2.0)
        }

        fn lossy(&mut self) -> Option<BitrateTarget> {
            self.interval(500, 25, 2.0) // 5 %
        }
    }

    fn sample(packets_received: u64, packets_lost: i64, jitter_ms: f64) -> NetworkSample {
        NetworkSample {
            packets_received,
            packets_lost,
            jitter_ms,
        }
    }

    #[test]
    fn clean_network_at_max_sends_nothing() {
        let mut feed = Feed::new(6000);
        for _ in 0..50 {
            assert_eq!(feed.clean(), None);
        }
        assert_eq!(feed.controller.target_kbps(), 6000);
    }

    #[test]
    fn one_lossy_interval_is_not_enough() {
        let mut feed = Feed::new(6000);
        assert_eq!(feed.lossy(), None);
        assert_eq!(feed.clean(), None);
        assert_eq!(feed.lossy(), None, "the streak was broken");
    }

    #[test]
    fn sustained_loss_steps_down() {
        let mut feed = Feed::new(6000);
        assert_eq!(feed.lossy(), None);
        assert_eq!(
            feed.lossy(),
            Some(BitrateTarget {
                kbps: 4200,
                reason: AdaptReason::PacketLoss
            })
        );
    }

    #[test]
    fn severe_loss_steps_down_at_once() {
        let mut feed = Feed::new(6000);
        let hint = feed
            .interval(500, 100, 2.0)
            .expect("20 % loss acts at once");
        assert_eq!(hint.kbps, 4200);
        assert_eq!(hint.reason, AdaptReason::PacketLoss);
    }

    #[test]
    fn high_jitter_steps_down_with_its_own_reason() {
        let mut feed = Feed::new(6000);
        assert_eq!(feed.interval(500, 0, 50.0), None);
        let hint = feed.interval(500, 0, 50.0).expect("sustained jitter");
        assert_eq!(hint.reason, AdaptReason::HighJitter);
    }

    #[test]
    fn hints_are_spaced_by_the_cooldown() {
        let mut feed = Feed::new(6000);
        assert!(feed.interval(500, 100, 2.0).is_some());
        assert_eq!(feed.interval(500, 100, 2.0), None, "cooling down");
        assert_eq!(feed.interval(500, 100, 2.0), None, "cooling down");
        assert_eq!(feed.interval(500, 100, 2.0).map(|h| h.kbps), Some(2940));
    }

    #[test]
    fn never_goes_below_the_floor() {
        let mut feed = Feed::new(6000);
        let mut last = 6000;
        for _ in 0..40 {
            if let Some(hint) = feed.interval(500, 100, 2.0) {
                assert!(hint.kbps < last);
                last = hint.kbps;
            }
        }
        assert_eq!(last, DEFAULT_FLOOR_KBPS);
        assert_eq!(feed.controller.target_kbps(), DEFAULT_FLOOR_KBPS);
    }

    #[test]
    fn recovers_slowly_and_never_above_max() {
        let mut feed = Feed::new(6000);
        feed.interval(500, 100, 2.0).expect("step down");
        // Cooldown, then CLEAN_TO_STEP_UP clean samples.
        let mut quiet = 0;
        let hint = loop {
            if let Some(hint) = feed.clean() {
                break hint;
            }
            quiet += 1;
        };
        assert!(quiet >= CLEAN_TO_STEP_UP as usize - 1, "{quiet}");
        assert_eq!(hint.reason, AdaptReason::Recovery);
        assert_eq!(hint.kbps, 4830);

        for _ in 0..100 {
            if let Some(hint) = feed.clean() {
                assert!(hint.kbps <= 6000);
            }
        }
        assert_eq!(feed.controller.target_kbps(), 6000);
    }

    #[test]
    fn idle_stream_says_nothing() {
        let mut feed = Feed::new(6000);
        // A still desktop: 10 packets per interval, half of them lost.
        for _ in 0..20 {
            assert_eq!(feed.interval(10, 5, 80.0), None);
        }
    }

    #[test]
    fn small_changes_near_the_limits_are_not_sent() {
        // Max barely above the floor: 0.7 × 520 clamps to 500, a 4 % change.
        let mut feed = Feed::new(520);
        for _ in 0..10 {
            assert_eq!(feed.interval(500, 100, 2.0), None);
        }
    }

    #[test]
    fn counters_going_backwards_do_not_panic() {
        let mut controller = BitrateController::new(6000);
        controller.update(sample(1000, 50, 1.0));
        // packets-lost can drop when duplicates arrive.
        assert_eq!(controller.update(sample(1500, 10, 1.0)), None);
        assert_eq!(controller.update(sample(1400, 10, 1.0)), None);
    }

    #[test]
    fn max_below_default_floor_is_respected() {
        let mut feed = Feed::new(300);
        for _ in 0..10 {
            if let Some(hint) = feed.interval(500, 100, 2.0) {
                assert!(hint.kbps <= 300);
            }
        }
    }
}
