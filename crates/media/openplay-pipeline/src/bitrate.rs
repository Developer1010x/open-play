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
//! previous sample, over the real time between the two. A sample more than
//! twice [`SAMPLE_SECONDS`] after the one before (a stats reply that timed
//! out) only starts a new baseline:
//!
//! - fewer than [`MIN_PACKETS`] packets in the interval says nothing (a still
//!   desktop sends almost nothing), so the sample is skipped and neither streak
//!   moves;
//! - **congested** = loss ≥ [`LOSS_BAD`] or jitter ≥ [`JITTER_BAD_MS`]. Two
//!   congested samples in a row step the target down; so does one with loss
//!   ≥ [`LOSS_SEVERE`]:
//!   - when the link is full (severe loss, or jitter: packets queue up) and
//!     the sender was busy (sending, by what got through and what was lost,
//!     at least 70 % of the target), to 90 % of what really got through
//!     (`bytes-received`), whatever the target said. That new rate is also as
//!     far as the quick way back may go;
//!   - the same with the sender well below the target is doubted: a still
//!     desktop sends little, and one burst of loss says nothing about the
//!     link. The step is the mild one below, with no cooldown (it changes
//!     nothing the sender does). Each further one right after steps down to
//!     what got through, but to 2000 kbps first, then by halves, with the quick way back:
//!     a sender held below the target by its own Quality preset is followed
//!     down to the link in a few samples, and a still screen that met two
//!     bursts does not end up with next to nothing. (A tablet, 26 December
//!     2026: from 4335 to 586 kbps in one step, and it stayed there);
//!   - for loss alone, most likely radio noise, to 85 %, and the quick way back
//!     may go to 90 % of the rate before;
//! - **clean** = loss < [`LOSS_BAD`] and jitter < [`JITTER_CLEAN_MS`]. Lost
//!   packets are sent again (NACK), so a little loss is noise to be repaired,
//!   not a sign that the link is full. [`CLEAN_TO_STEP_UP`] clean samples in a
//!   row step the target up: by 25 % up to the quick way back, by 15 % above;
//! - anything in between resets both streaks;
//! - the target stays within `[floor, max]`, where `max` is the negotiated
//!   `max_bitrate_kbps` and the floor [`DEFAULT_FLOOR_KBPS`]. A floor relative
//!   to `max` would keep a slow link, or a sender far below `max`, over the
//!   link for good;
//! - on a full link a step down or two cures the jitter. If it is as bad after
//!   [`DELAY_STEPS_IN_VAIN`] of them with nothing lost, it is the Wi-Fi's own: the
//!   target goes back to 85 % of where it was before them, and jitter is ignored
//!   until packets are lost. (A tablet, 25 December 2026: 40 to 90 ms at any
//!   rate; cutting for it took the picture to 500 kbps within two minutes);
//! - loss below [`LOSS_SEVERE`] with no jitter that outlives
//!   [`LOSS_STEPS_IN_VAIN`] steps down is radio noise too: the target goes back
//!   to 85 % of where it was before them, and such loss is ignored, as it is
//!   repaired, until loss is severe or packets queue up. Meanwhile a sample
//!   without loss counts as clean whatever its jitter. (The same tablet sending,
//!   26 December 2026: 2 % loss at any rate; it went from 5100 to 854 kbps in
//!   two and a half minutes);
//! - after a step down, [`COOLDOWN_SAMPLES`] samples pass, ignored, before the
//!   next decision (the step must take effect first); none after a step up. A
//!   change smaller than [`MIN_CHANGE_FRACTION`] of the target is not sent.
//!
//! Down is quicker than up: overshooting a full link costs frozen video,
//! undershooting costs some sharpness. The traces in the tests show the cases:
//! a noisy link keeps most of its rate, a link that narrows for a minute is
//! followed down and back up, and a link slower than the sender's preset is
//! followed too.
//!
//! [`ReceiverPipeline::network_sample`]: crate::ReceiverPipeline::network_sample

/// Fewer packets than this in one interval is not enough to judge loss.
pub const MIN_PACKETS: u64 = 30;
/// Loss fraction at or above which an interval counts as congested.
pub const LOSS_BAD: f64 = 0.02;
/// Loss fraction at or above which one interval is enough to step down.
pub const LOSS_SEVERE: f64 = 0.10;
/// Jitter (ms) at or above which an interval counts as congested.
pub const JITTER_BAD_MS: f64 = 30.0;
/// Jitter (ms) below which an interval counts as clean.
pub const JITTER_CLEAN_MS: f64 = 15.0;
/// Congested samples in a row needed to step down (when loss is not severe).
pub const BAD_TO_STEP_DOWN: u32 = 2;
/// Clean samples in a row needed to step up.
pub const CLEAN_TO_STEP_UP: u32 = 3;
/// Samples that must pass after a change before the next one.
pub const COOLDOWN_SAMPLES: u32 = 2;
/// Smallest change worth telling the sender about, as a fraction of the target.
pub const MIN_CHANGE_FRACTION: f64 = 0.05;
/// Lowest target, unless the negotiated maximum is lower still.
pub const DEFAULT_FLOOR_KBPS: u32 = 500;

/// Seconds between two samples (the receiver's liveness tick). A sample more
/// than twice this after the one before (a stats reply that timed out, a
/// stall) only starts a new baseline.
pub const SAMPLE_SECONDS: f64 = 2.0;
/// Share of the target the sender must have been sending for what got through
/// to be taken as the link's capacity.
const BUSY: f64 = 0.7;
/// Step down for loss alone (radio noise, most likely): the share kept.
const STEP_DOWN_MILD: f64 = 0.85;
/// Step down for a full link: the share of what got through that is kept.
const BELOW_CAPACITY: f64 = 0.9;
/// While the sender is far below the target, one step goes no lower than this
/// (text is still sharp at it), or than half the target once below twice that.
const STILL_SHARP_KBPS: f64 = 2000.0;
const HALF: f64 = 0.5;
/// Step up towards the rate before a loss-only step down, and beyond it.
const STEP_BACK: f64 = 1.25;
const STEP_PROBE: f64 = 1.15;
/// Steps down for delay alone, one after another, that cured nothing: then the
/// delay is not of our making.
const DELAY_STEPS_IN_VAIN: u32 = 3;
/// Steps down for mild loss alone, with no step up between them, that cured
/// nothing: then the loss is not of our making.
const LOSS_STEPS_IN_VAIN: u32 = 2;
/// Share of the rate before a loss-only step down that the quick way back reaches.
const BACK_TO: f64 = 0.9;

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
    /// `bytes-received`: payload bytes that got through.
    pub bytes_received: u64,
    /// When the stats were read; rates are over the real time between samples.
    pub at: std::time::Instant,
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
    /// Where the quick way back may go: 90 % of the rate before a step down
    /// for loss alone. After a step down for a full link it is that new rate,
    /// so the target only feels its way up again.
    back_to_kbps: u32,
    previous: Option<NetworkSample>,
    bad_streak: u32,
    clean_streak: u32,
    cooldown: u32,
    /// The previous sample stepped down for a full link while the sender was
    /// far below the target, so only mildly (see `update`).
    doubted: bool,
    /// Steps down for delay alone since the last clean or lossy sample, and the
    /// target before the first of them.
    delay_steps: u32,
    before_delay_kbps: u32,
    /// Those steps cured nothing: jitter says nothing about this link.
    ignore_delay: bool,
    /// The same for loss that is not severe: steps since the last step up, the
    /// target before them, and whether it says nothing about this link.
    loss_steps: u32,
    before_loss_kbps: u32,
    ignore_mild_loss: bool,
}

impl BitrateController {
    /// Starts at `max_kbps`, the negotiated maximum, which is what the sender is
    /// assumed to be encoding at.
    pub fn new(max_kbps: u32) -> Self {
        Self {
            max_kbps,
            floor_kbps: DEFAULT_FLOOR_KBPS.min(max_kbps),
            target_kbps: max_kbps,
            back_to_kbps: max_kbps,
            previous: None,
            bad_streak: 0,
            clean_streak: 0,
            cooldown: 0,
            doubted: false,
            delay_steps: 0,
            before_delay_kbps: max_kbps,
            ignore_delay: false,
            loss_steps: 0,
            before_loss_kbps: max_kbps,
            ignore_mild_loss: false,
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
        let seconds = sample
            .at
            .saturating_duration_since(previous.at)
            .as_secs_f64();
        if seconds > 2.0 * SAMPLE_SECONDS || seconds <= 0.0 {
            // Counters over an unknown stretch say nothing about this moment.
            self.doubted = false;
            return None;
        }
        let doubted = std::mem::take(&mut self.doubted);
        // A change is still settling: what this sample shows is mostly from
        // before it, so it neither moves the target nor counts towards a
        // streak. Idle samples count too, so the spacing is in time.
        if self.cooldown > 0 {
            self.cooldown -= 1;
            self.bad_streak = 0;
            self.clean_streak = 0;
            return None;
        }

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
        // What really got through, in kbps; 0 if the stats have no bytes.
        let delivered = sample
            .bytes_received
            .saturating_sub(previous.bytes_received) as f64
            * 8.0
            / 1000.0
            / seconds;
        // What the sender sent: what got through plus what was lost.
        let sent = delivered / (1.0 - loss).max(f64::EPSILON);

        let severe = loss >= LOSS_SEVERE;
        let delayed = sample.jitter_ms >= JITTER_BAD_MS && !self.ignore_delay;
        if severe || delayed {
            // The link itself is in trouble: its losses count again.
            self.ignore_mild_loss = false;
            self.loss_steps = 0;
        }
        let congested = delayed || (loss >= LOSS_BAD && !self.ignore_mild_loss);
        let clean =
            loss < LOSS_BAD && (sample.jitter_ms < JITTER_CLEAN_MS || self.ignore_mild_loss);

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

        if loss >= LOSS_BAD {
            self.ignore_delay = false;
        }
        // In between is not cured.
        if loss >= LOSS_BAD || clean {
            self.delay_steps = 0;
        }

        let target = f64::from(self.target_kbps);
        let in_vain =
            self.delay_steps >= DELAY_STEPS_IN_VAIN && self.bad_streak >= BAD_TO_STEP_DOWN;
        let (wanted, back_to, reason) = if in_vain {
            self.ignore_delay = true;
            self.delay_steps = 0;
            let wanted = f64::from(self.before_delay_kbps) * STEP_DOWN_MILD;
            (
                wanted.max(target),
                wanted.max(target),
                AdaptReason::Recovery,
            )
        } else if self.loss_steps >= LOSS_STEPS_IN_VAIN && self.bad_streak >= BAD_TO_STEP_DOWN {
            self.ignore_mild_loss = true;
            self.loss_steps = 0;
            let wanted = (f64::from(self.before_loss_kbps) * STEP_DOWN_MILD).max(target);
            (wanted, wanted, AdaptReason::Recovery)
        } else if severe || self.bad_streak >= BAD_TO_STEP_DOWN {
            let reason = if loss >= LOSS_BAD {
                AdaptReason::PacketLoss
            } else {
                AdaptReason::HighJitter
            };
            let busy = sent >= target * BUSY;
            if (severe || delayed) && delivered > 0.0 && !busy && doubted {
                // Again, and the sender still far below the target. It may be
                // a slow link under a sender with a low preset, so go down to
                // what got through, but not in one step: a still desktop sends
                // a trickle, which says nothing about what the link carries.
                self.doubted = true;
                let wanted = (delivered * BELOW_CAPACITY)
                    .max((target * HALF).min(STILL_SHARP_KBPS))
                    .min(target * STEP_DOWN_MILD);
                (wanted, target * BACK_TO, reason)
            } else if (severe || delayed) && delivered > 0.0 && busy {
                // The link is full: what got through is what it carries,
                // whatever the target says (the sender may be well below it).
                let wanted = (delivered * BELOW_CAPACITY).min(target * STEP_DOWN_MILD);
                (wanted, wanted, reason)
            } else if (severe || delayed) && delivered > 0.0 {
                // The sender was far below the target: a still desktop sends
                // little, and one burst of loss then says nothing about the
                // link. Step down mildly, keeping the quick way back.
                self.doubted = true;
                (target * STEP_DOWN_MILD, target * BACK_TO, reason)
            } else {
                (target * STEP_DOWN_MILD, target * BACK_TO, reason)
            }
        } else if self.clean_streak >= CLEAN_TO_STEP_UP {
            // Quickly back to just under the rate before a loss-only step
            // down, then feel the way.
            let back_to = f64::from(self.back_to_kbps);
            let wanted = if target < back_to * (1.0 - MIN_CHANGE_FRACTION) {
                (target * STEP_BACK).min(back_to)
            } else {
                target * STEP_PROBE
            };
            (wanted, back_to, AdaptReason::Recovery)
        } else {
            return None;
        };

        let next = (wanted.round() as u32).clamp(self.floor_kbps, self.max_kbps);
        let change = next.abs_diff(self.target_kbps) as f64;
        if change < target * MIN_CHANGE_FRACTION || change == 0.0 {
            return None;
        }

        if reason == AdaptReason::HighJitter {
            if self.delay_steps == 0 {
                self.before_delay_kbps = self.target_kbps;
            }
            self.delay_steps += 1;
        }
        match reason {
            AdaptReason::PacketLoss if !severe && !delayed => {
                if self.loss_steps == 0 {
                    self.before_loss_kbps = self.target_kbps;
                }
                self.loss_steps += 1;
            }
            _ => self.loss_steps = 0,
        }
        self.back_to_kbps = (back_to.round() as u32).clamp(self.floor_kbps, self.max_kbps);
        self.target_kbps = next;
        self.bad_streak = 0;
        self.clean_streak = 0;
        // Only a step down needs time to settle. Going up is checked by the
        // next samples anyway, and waiting there only slows recovery.
        // A doubted step changes nothing the sender does (it is below both
        // targets), so there is nothing to settle either.
        if reason != AdaptReason::Recovery && !self.doubted {
            self.cooldown = COOLDOWN_SAMPLES;
        }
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
            // No byte counts, as from a build that reports none: the
            // controller can then only go by loss and jitter.
            self.controller.update(NetworkSample {
                bytes_received: 0,
                ..sample(self.received, self.lost, jitter_ms)
            })
        }

        fn clean(&mut self) -> Option<BitrateTarget> {
            self.interval(500, 0, 2.0)
        }

        fn lossy(&mut self) -> Option<BitrateTarget> {
            self.interval(500, 25, 2.0) // 5 %
        }
    }

    use std::cell::Cell;
    use std::time::{Duration, Instant};

    thread_local! {
        /// The test's clock: each test runs on its own thread.
        static CLOCK: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    /// The time of the next sample: [`SAMPLE_SECONDS`] after the one before.
    fn tick() -> Instant {
        let next = CLOCK.get().map_or_else(Instant::now, |t| {
            t + Duration::from_secs_f64(SAMPLE_SECONDS)
        });
        CLOCK.set(Some(next));
        next
    }

    /// Makes the next sample come `seconds` late.
    fn stall(seconds: f64) {
        let now = CLOCK.get().unwrap_or_else(Instant::now);
        CLOCK.set(Some(now + Duration::from_secs_f64(seconds)));
    }

    /// A sample whose bytes match its packets (1200 bytes each).
    fn sample(packets_received: u64, packets_lost: i64, jitter_ms: f64) -> NetworkSample {
        NetworkSample {
            packets_received,
            packets_lost,
            jitter_ms,
            bytes_received: packets_received * 1200,
            at: tick(),
        }
    }

    /// Wi-Fi that is uneven whatever is sent, as a cheap tablet's: the picture
    /// must not be cut to nothing for it.
    #[test]
    fn delay_that_stepping_down_does_not_cure_is_ignored_until_there_is_loss() {
        let mut feed = Feed::new(4096);
        let mut lowest = 4096;
        for _ in 0..200 {
            feed.interval(500, 0, 60.0);
            lowest = lowest.min(feed.controller.target_kbps());
        }
        assert!(lowest > 2400, "went down to {lowest}");
        assert_eq!(feed.controller.target_kbps(), 3482);
        // Real loss is still followed.
        for _ in 0..10 {
            feed.interval(500, 60, 60.0);
        }
        let after_loss = feed.controller.target_kbps();
        assert!(after_loss < 2400, "{after_loss}");
    }

    /// A little loss at any rate, never a calm moment: the tablet of 26 December.
    #[test]
    fn mild_loss_that_stepping_down_does_not_cure_is_ignored_until_it_is_severe() {
        let mut feed = Feed::new(6000);
        let mut lowest = 6000;
        for i in 0..200 {
            // Two samples in three lose 3 %; the jitter is never low enough to be calm.
            feed.interval(500, if i % 3 == 0 { 0 } else { 15 }, 20.0);
            lowest = lowest.min(feed.controller.target_kbps());
        }
        assert!(lowest > 4000, "went down to {lowest}");
        assert!(feed.controller.target_kbps() >= 5100);
        // A link that really fails is still followed, at once.
        // (No byte counts in this feed, so only by 15 % a step.)
        assert!(feed.interval(200, 60, 60.0).is_some());
        for _ in 0..30 {
            feed.interval(200, 60, 60.0);
        }
        let after = feed.controller.target_kbps();
        assert!(after < 2000, "{after}");
    }

    /// Writes (or checks) `fixtures/bitrate/trace.csv`, which the Kotlin port
    /// replays. After a wanted change:
    /// `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-pipeline --lib bitrate`
    #[test]
    fn the_shared_trace_is_what_this_controller_answers() {
        use std::fmt::Write;
        let mut out = String::from(
            "# trace,max_kbps,at_ms,packets_received,packets_lost,jitter_ms,bytes_received,answer\n",
        );
        let mut seed: u32 = 1;
        let mut random = |below: u32| {
            // xorshift32: the same numbers on every machine.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        };
        let start = Instant::now();
        for (trace, max) in [6000u32, 4096, 15000, 700, 300].into_iter().enumerate() {
            let mut controller = BitrateController::new(max);
            let (mut at, mut received, mut lost, mut bytes) = (0u64, 0u64, 0i64, 0u64);
            for step in 0..80 {
                at += if random(15) == 0 {
                    5000
                } else {
                    1900 + u64::from(random(200))
                };
                // Calm stretches between bad ones, so it steps both ways.
                let calm = (step / 10) % 2 == 0;
                let most = if random(8) == 0 { 40 } else { 1200 };
                let packets = u64::from(random(most));
                // The second trace: a little loss and some jitter, never calm.
                let uneven = trace == 1;
                let gone = if uneven {
                    packets * u64::from(random(7)) / 100
                } else if calm || (step / 10) % 4 == 3 {
                    0
                } else {
                    packets * u64::from(random(25)) / 100
                };
                received += packets - gone;
                lost += gone as i64 - i64::from(random(20) == 0);
                bytes += (packets - gone) * u64::from(700 + random(500));
                let jitter = if uneven {
                    16 + random(12)
                } else {
                    random(if calm { 12 } else { 45 })
                };
                let answer = controller
                    .update(NetworkSample {
                        packets_received: received,
                        packets_lost: lost,
                        jitter_ms: f64::from(jitter),
                        bytes_received: bytes,
                        at: start + Duration::from_millis(at),
                    })
                    .map_or("-".to_string(), |t| {
                        let reason = match t.reason {
                            AdaptReason::PacketLoss => "packet_loss",
                            AdaptReason::HighJitter => "high_rtt",
                            AdaptReason::Recovery => "recovery",
                        };
                        format!("{} {reason}", t.kbps)
                    });
                writeln!(
                    out,
                    "{trace},{max},{at},{received},{lost},{jitter},{bytes},{answer}"
                )
                .unwrap();
            }
        }
        for reason in ["packet_loss", "high_rtt", "recovery"] {
            assert!(out.contains(reason), "the trace never shows {reason}");
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/bitrate/trace.csv"
        );
        if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
            std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
            std::fs::write(path, &out).unwrap();
        }
        let saved = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert!(saved == out, "fixtures/bitrate/trace.csv is out of date");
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
            // 5 % lost: the mildest step, to 85 %.
            Some(BitrateTarget {
                kbps: 5100,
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
        // Not knowing what got through, the mild step.
        assert_eq!(hint.kbps, 5100);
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
        assert_eq!(feed.interval(500, 100, 2.0).map(|h| h.kbps), Some(4335));
    }

    #[test]
    fn never_goes_below_the_floor() {
        let floor = DEFAULT_FLOOR_KBPS;
        let mut feed = Feed::new(6000);
        let mut last = 6000;
        for _ in 0..80 {
            if let Some(hint) = feed.interval(500, 100, 2.0) {
                assert!(hint.kbps < last);
                last = hint.kbps;
            }
        }
        // Down to the floor, but a last step of under 5 % is not sent.
        assert!(
            last >= floor && f64::from(last) <= f64::from(floor) * 1.06,
            "{last}"
        );
        // A maximum below the floor is the floor.
        assert_eq!(BitrateController::new(300).floor_kbps, 300);
    }

    #[test]
    fn recovers_quickly_to_near_the_last_rate_then_feels_its_way() {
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
        // Straight back to 90 % of the 6000 that failed.
        assert_eq!(hint.kbps, 5400);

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
        // Max barely above the floor: 0.72 × 520 clamps to 500, a 4 % change.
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

    /// What a link does over one 2-second sample: what it can carry, and the
    /// loss it has anyway (radio noise, not congestion).
    #[derive(Clone, Copy)]
    struct Second {
        capacity_kbps: f64,
        noise: f64,
    }

    struct Run {
        /// Mean of min(target, capacity) / max.
        used: f64,
        /// Seconds spent sending more than the link carries.
        over_seconds: u32,
        /// Seconds after the last congested sample until the target is back
        /// at 90 % of max; `None` if it never is.
        recovery_seconds: Option<u32>,
        lowest: u32,
    }

    /// Plays `trace` (one entry per 2-second sample) against the controller.
    /// The sender encodes at the target, but never above `sender_kbps` (its
    /// own Quality preset, which the receiver does not know). Sending above
    /// capacity loses the excess and adds jitter.
    fn simulate(max: u32, sender_kbps: u32, trace: &[Second]) -> Run {
        let mut controller = BitrateController::new(max);
        let (mut received, mut lost, mut bytes) = (0u64, 0i64, 0u64);
        controller.update(sample(0, 0, 1.0));
        let (mut used, mut over_seconds, mut lowest) = (0.0, 0, max);
        let mut last_congested = None;
        let mut back_at = None;
        for (i, second) in trace.iter().enumerate() {
            let sent = f64::from(controller.target_kbps().min(sender_kbps));
            let over = (1.0 - second.capacity_kbps / sent).max(0.0);
            if over > 0.0 {
                over_seconds += 2;
                last_congested = Some(i);
                back_at = None;
            }
            let loss = (over + second.noise).min(1.0);
            let packets = (sent * 2000.0 / 9600.0) as u64;
            let gone = (packets as f64 * loss) as u64;
            received += packets - gone;
            lost += gone as i64;
            bytes += (packets - gone) * 1200;
            let jitter = if over > 0.0 { 40.0 } else { 3.0 };
            controller.update(NetworkSample {
                packets_received: received,
                packets_lost: lost,
                jitter_ms: jitter,
                bytes_received: bytes,
                at: tick(),
            });
            let now = controller.target_kbps().min(sender_kbps);
            lowest = lowest.min(now);
            used += sent.min(second.capacity_kbps) / f64::from(max.min(sender_kbps));
            if back_at.is_none() && f64::from(now) >= 0.9 * f64::from(max.min(sender_kbps)) {
                back_at = Some(i);
            }
        }
        Run {
            used: used / trace.len() as f64,
            over_seconds,
            recovery_seconds: match (last_congested, back_at) {
                (None, _) => Some(0),
                (Some(c), Some(b)) => Some((b.saturating_sub(c) * 2) as u32),
                (Some(_), None) => None,
            },
            lowest,
        }
    }

    fn steady(capacity_kbps: f64, noise: f64, samples: usize) -> Vec<Second> {
        vec![
            Second {
                capacity_kbps,
                noise
            };
            samples
        ]
    }

    /// The 18 Dec Wi-Fi: room to spare, but bursts of a few per cent loss
    /// every half minute or so.
    fn noisy_wifi() -> Vec<Second> {
        let mut trace = Vec::new();
        for _ in 0..10 {
            trace.extend(steady(20_000.0, 0.008, 13));
            trace.extend(steady(20_000.0, 0.05, 2));
        }
        trace
    }

    /// The link really narrows to 2.5 Mbps for a minute, then opens again.
    fn narrowing() -> Vec<Second> {
        let mut trace = steady(20_000.0, 0.0, 10);
        trace.extend(steady(2_500.0, 0.0, 30));
        trace.extend(steady(20_000.0, 0.0, 60));
        trace
    }

    fn report(name: &str, run: &Run) {
        eprintln!(
            "{name:<12} used {:>4.0} %  over capacity {:>3} s  lowest {:>5} kbps  back to 90 % after {:?} s",
            run.used * 100.0,
            run.over_seconds,
            run.lowest,
            run.recovery_seconds
        );
    }

    #[test]
    fn noise_on_a_wide_link_costs_little() {
        let run = simulate(6000, 6000, &noisy_wifi());
        report("noisy wifi", &run);
        // Before the change of 22 Dec 2026: 34 % used, down to 500 kbps.
        assert!(run.used > 0.85, "{}", run.used);
        assert!(run.lowest >= 6000 / 2, "{}", run.lowest);
    }

    #[test]
    fn a_narrow_link_is_followed_down_and_back_up() {
        let run = simulate(6000, 6000, &narrowing());
        report("narrowing", &run);
        // Before the changes of 22 Dec 2026: 20 s over, back after 80 s.
        assert!(run.over_seconds <= 20, "{}", run.over_seconds);
        assert!(
            run.recovery_seconds.is_some_and(|s| s <= 40),
            "{:?}",
            run.recovery_seconds
        );
    }

    #[test]
    fn a_full_link_steps_down_to_what_got_through() {
        let mut controller = BitrateController::new(6000);
        controller.update(sample(0, 0, 1.0));
        // 80 % lost and 1000 kbps got through: the sender sent 5000, near
        // its target, so the link carries 1000.
        let through = NetworkSample {
            packets_received: 200,
            packets_lost: 800,
            jitter_ms: 40.0,
            bytes_received: 250_000,
            at: tick(),
        };
        assert_eq!(
            controller.update(through),
            Some(BitrateTarget {
                kbps: 900,
                reason: AdaptReason::PacketLoss
            })
        );
    }

    /// A 1 Mbps link under a 6000 kbps maximum: a floor of a quarter of the
    /// maximum (1500) would keep the target above the link for good.
    #[test]
    fn a_link_below_a_quarter_of_the_max_is_still_followed() {
        let run = simulate(6000, 6000, &steady(1_000.0, 0.0, 30));
        report("1 Mbps link", &run);
        // Before: 60 s, the whole run, as the floor was 1500. What is left
        // is the controller feeling its way up (two samples per try).
        assert!(
            run.over_seconds <= 16,
            "{} s over capacity",
            run.over_seconds
        );
        assert!(run.lowest <= 1_000, "{}", run.lowest);
    }

    /// The sender casts at Light (2000 kbps) to a receiver whose maximum is
    /// 20000, over a 1 Mbps link. The sender clamps every hint to 2000, so
    /// only a target under 2000 slows it down.
    #[test]
    fn a_sender_below_the_receivers_max_is_slowed_down_in_time() {
        let run = simulate(20_000, 2_000, &steady(1_000.0, 0.0, 30));
        report("light sender", &run);
        // Before: 60 s, the whole run.
        assert!(
            run.over_seconds <= 16,
            "{} s over capacity",
            run.over_seconds
        );
    }

    /// A still desktop: the sender sends 400 of its 6000, then one burst of
    /// loss. Before 22 Dec 2026 (round 3) the target fell to 500 and took
    /// over a minute and a half to climb back.
    #[test]
    fn one_burst_on_a_still_desktop_costs_little() {
        let mut controller = BitrateController::new(6000);
        let (mut received, mut lost) = (0u64, 0i64);
        let mut step = |packets: u64, gone: u64| {
            received += packets - gone;
            lost += gone as i64;
            controller.update(sample(received, lost, 3.0))
        };
        // 400 kbps over 2 s, in 1200-byte packets.
        let packets = 400 * 2000 / 9600;
        step(0, 0);
        let mut lowest = u32::MAX;
        let hint = step(packets, packets / 5).expect("20 % loss acts at once");
        lowest = lowest.min(hint.kbps);
        let mut seconds = 0;
        let mut back = None;
        for _ in 0..10 {
            seconds += 2;
            if let Some(hint) = step(packets, 0) {
                lowest = lowest.min(hint.kbps);
                if hint.kbps >= 5000 {
                    back = Some(seconds);
                    break;
                }
            }
        }
        assert!(lowest >= 5000, "fell to {lowest}");
        assert!(back.is_some_and(|s| s <= 20), "back after {back:?} s");
    }

    /// The tablet of 26 December: its screen still, two bursts one after another.
    #[test]
    fn two_bursts_on_a_still_screen_do_not_take_the_picture_to_nothing() {
        let mut controller = BitrateController::new(6000);
        let (mut received, mut lost) = (0u64, 0i64);
        let mut step = |packets: u64, gone: u64| {
            received += packets - gone;
            lost += gone as i64;
            controller.update(sample(received, lost, 3.0));
            controller.target_kbps()
        };
        step(0, 0);
        step(140, 20);
        assert!(step(140, 20) >= 2000);
        let mut now = 0;
        for _ in 0..12 {
            now = step(140, 0);
        }
        assert!(now >= 4500, "back at {now} after 24 s");
    }

    /// A stats reply that times out leaves a 4 s gap: counted over 2 s, what
    /// got through would read double and the sender would look busy.
    #[test]
    fn a_late_sample_only_starts_a_new_baseline() {
        let mut controller = BitrateController::new(6000);
        controller.update(sample(0, 0, 1.0));
        stall(6.0);
        // 8 s of traffic with 20 % lost. Read as 2 s it is four times the
        // rate, and was taken for the link's capacity (1728 kbps).
        let late = sample(400, 100, 40.0);
        assert_eq!(controller.update(late), None);
        assert_eq!(controller.target_kbps(), 6000);
    }

    /// The real time between samples is used, not the nominal 2 s.
    #[test]
    fn rates_are_over_the_real_time_between_samples() {
        let mut controller = BitrateController::new(6000);
        controller.update(sample(0, 0, 1.0));
        // 3 s since the last sample (within the limit). 1000 kbps got
        // through and 80 % was lost: 5000 sent, a busy sender.
        stall(1.0);
        let through = NetworkSample {
            packets_received: 300,
            packets_lost: 1200,
            jitter_ms: 40.0,
            bytes_received: 375_000,
            at: tick(),
        };
        // Over a nominal 2 s it would read 1500 through, and give 1350.
        assert_eq!(controller.update(through).map(|h| h.kbps), Some(900));
    }
}
