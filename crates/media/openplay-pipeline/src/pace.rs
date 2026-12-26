//! Spreads the packets of a large frame over a few milliseconds.
//!
//! A keyframe is a hundred packets or more, and `rtph264pay` hands them over at
//! once. A weak Wi-Fi link drops part of such a burst, the receiver has to ask
//! for those packets again, and the picture stands still meanwhile: every cast
//! to a tablet lost 50 packets or more in its first second.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;

/// Rate at which packets leave. Well above any video bitrate used here, so only
/// a burst is held back: 100 packets of 1200 bytes take 40 ms.
const BYTES_PER_SECOND: u64 = 3_000_000;
// 15 Mbps is the highest quality preset.
const _: () = assert!(BYTES_PER_SECOND * 8 > 15_000_000 * 3 / 2);
/// What may go at once: an ordinary frame is not held back at all.
const BURST: Duration = Duration::from_millis(5);

/// When the packets sent so far would have left at the fixed rate.
struct Pace {
    free_at: Instant,
}

impl Pace {
    /// How long to hold `bytes` which are ready at `now`.
    fn hold(&mut self, bytes: usize, now: Instant) -> Duration {
        let start = self.free_at.max(now);
        self.free_at =
            start + Duration::from_nanos(bytes as u64 * 1_000_000_000 / BYTES_PER_SECOND);
        start.duration_since(now).saturating_sub(BURST)
    }
}

/// Holds each buffer leaving `pad` until its turn. The pad must belong to a
/// thread of its own (the source pad of a queue), which is what sleeps.
pub(crate) fn pace(pad: &gst::Pad) {
    let pace = Mutex::new(Pace {
        free_at: Instant::now(),
    });
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(buffer) = info.buffer() {
            let hold = pace
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .hold(buffer.size(), Instant::now());
            // A shorter sleep than this is not kept by the system anyway.
            if hold >= Duration::from_millis(1) {
                std::thread::sleep(hold);
            }
        }
        gst::PadProbeReturn::Ok
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_frame_goes_at_once_and_a_keyframe_is_spread() {
        let now = Instant::now();
        let mut pace = Pace { free_at: now };
        // 4 Mbps at 30 frames a second is 14 packets a frame.
        for _ in 0..12 {
            assert_eq!(pace.hold(1200, now), Duration::ZERO);
        }
        let mut pace = Pace { free_at: now };
        let last = (0..150).map(|_| pace.hold(1200, now)).last().unwrap();
        assert!(
            last > Duration::from_millis(45) && last < Duration::from_millis(65),
            "{last:?}"
        );
        // The time gone by counts, so nothing is owed after a pause.
        assert_eq!(
            pace.hold(1200, now + Duration::from_secs(1)),
            Duration::ZERO
        );
    }
}
