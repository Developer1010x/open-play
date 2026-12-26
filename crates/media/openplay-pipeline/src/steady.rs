//! A constant frame rate from a screen source that sends only what changed.
//!
//! A Wayland compositor sends a frame when the screen changes and nothing in
//! between. `videorate` cannot fill such a gap in time: it makes the missing
//! frames only when the next real one comes, all at once, and the one-frame
//! queue before the encoder throws that burst away. `pipewiresrc`'s
//! `keepalive-time` is meant to help, but on a real GNOME Second Screen
//! (PipeWire 1.6.2, 25 December 2026) only about 6 frames a second went out.
//! A receiver's decoder that holds a frame until the next one then shows
//! everything late: 390 ms on a Lenovo TB-X304L, and most frames not at all.
//!
//! [`steady_rate`] keeps the latest picture and sends it at each tick of a
//! clock of its own, changed or not. An unchanged picture costs the encoder
//! next to nothing in bits.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use tracing::debug;

use crate::PipelineError;

/// The latest picture, and whether there will be more.
#[derive(Default)]
struct Latest {
    sample: Option<gst::Sample>,
    ended: bool,
}

/// Makes the two ends: link the source's chain to the first, and the second to
/// the encoder's. Pictures come out as NV12 at `framerate`.
pub(crate) fn steady_rate(framerate: u32) -> Result<(gst::Element, gst::Element), PipelineError> {
    let framerate = framerate.max(1);
    let out = gst_app::AppSrc::builder()
        .name("steady_src")
        .format(gst::Format::Time)
        .is_live(true)
        .block(false)
        .build();
    let shared = Arc::new((Mutex::new(Latest::default()), Condvar::new()));

    // The thread ends when the pipeline stops: `AppSrc` then refuses the push,
    // or is gone. It never keeps the pipeline alive, as it holds a weak
    // reference between two ticks.
    let (weak, seen) = (out.downgrade(), Arc::clone(&shared));
    std::thread::Builder::new()
        .name("steady-rate".into())
        .spawn(move || run(&weak, &seen, framerate))
        .map_err(|e| PipelineError::Gstreamer(format!("steady-rate thread: {e}")))?;

    let (on_sample, on_eos) = (Arc::clone(&shared), shared);
    let sink = gst_app::AppSink::builder()
        .name("steady_sink")
        .caps(
            // 4:2:0, else `videoconvert` may choose 4:4:4 for an RGB desktop,
            // and baseline H.264 rejects that.
            &gst::Caps::builder("video/x-raw")
                .field("format", "NV12")
                .build(),
        )
        .max_buffers(1)
        .drop(true)
        .sync(false)
        // Must not hold the pipeline back until it has a picture: the sinks after
        // the other end get theirs only from this one, once it plays.
        .async_(false)
        .callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let (latest, changed) = &*on_sample;
                    lock(latest).sample = Some(sample);
                    changed.notify_one();
                    Ok(gst::FlowSuccess::Ok)
                })
                .eos(move |_| {
                    let (latest, changed) = &*on_eos;
                    lock(latest).ended = true;
                    changed.notify_one();
                })
                .build(),
        )
        .build();
    Ok((sink.upcast(), out.upcast()))
}

fn lock(latest: &Mutex<Latest>) -> std::sync::MutexGuard<'_, Latest> {
    latest.lock().unwrap_or_else(PoisonError::into_inner)
}

fn run(
    out: &gst::glib::WeakRef<gst_app::AppSrc>,
    shared: &(Mutex<Latest>, Condvar),
    framerate: u32,
) {
    let interval = Duration::from_secs(1) / framerate;
    let (latest, changed) = shared;
    let mut caps: Option<(gst::Caps, gst::Caps)> = None;
    let mut last_pts = None;
    let mut next = Instant::now();
    loop {
        // Wait for the first picture, then only for the tick.
        let (sample, ended) = {
            let mut now = lock(latest);
            if now.sample.is_none() && !now.ended {
                now = changed
                    .wait_timeout(now, Duration::from_millis(200))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            (now.sample.clone(), now.ended)
        };
        let Some(out) = out.upgrade() else { return };
        if ended {
            let _ = out.end_of_stream();
            return;
        }
        let Some(sample) = sample else {
            next = Instant::now();
            continue;
        };
        let (Some(buffer), Some(from)) = (sample.buffer(), sample.caps()) else {
            return;
        };
        // New caps only if the source's changed (a resized window).
        if caps.as_ref().is_none_or(|(seen, _)| seen.as_ref() != from) {
            let mut fixed = from.to_owned();
            fixed
                .make_mut()
                .set("framerate", gst::Fraction::new(framerate as i32, 1));
            out.set_caps(Some(&fixed));
            caps = Some((from.to_owned(), fixed));
        }
        // A new buffer over the same memory: nothing is copied.
        let mut again = buffer.copy();
        if let Some(again) = again.get_mut() {
            // Strictly rising, or the encoder refuses the frame.
            let pts = out
                .current_running_time()
                .max(last_pts.map(|t: gst::ClockTime| t + gst::ClockTime::from_useconds(1)));
            last_pts = pts;
            again.set_pts(pts);
            again.set_dts(None);
            again.set_duration(gst::ClockTime::from_nseconds(interval.as_nanos() as u64));
        }
        if let Err(e) = out.push_buffer(again) {
            debug!(?e, "Steady rate stopped");
            return;
        }
        drop(out);
        // From the last tick, not from now, so the rate does not drift. After a
        // stall go on from now: a burst is what this is here to avoid.
        next += interval;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source with `fps` real frames a second, through the steady rate at 30,
    /// for `seconds`: the gaps between frames coming out, in ms.
    fn gaps(fps: i32, frames: i32, seconds: f64) -> (Vec<f64>, bool) {
        gst::init().unwrap();
        let pipeline = gst::Pipeline::new();
        let src = gst::ElementFactory::make("videotestsrc")
            .property("is-live", true)
            .property("num-buffers", frames)
            .build()
            .unwrap();
        let slow = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("format", "NV12")
                    .field("width", 320i32)
                    .field("height", 200i32)
                    .field("framerate", gst::Fraction::new(fps, 1))
                    .build(),
            )
            .build()
            .unwrap();
        let (into, out) = steady_rate(30).unwrap();
        let end = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .build()
            .unwrap();
        pipeline.add_many([&src, &slow, &into, &out, &end]).unwrap();
        gst::Element::link_many([&src, &slow, &into]).unwrap();
        out.link(&end).unwrap();
        let times = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&times);
        end.static_pad("sink")
            .unwrap()
            .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                let pts = info.buffer().and_then(|b| b.pts());
                seen.lock().unwrap().push((Instant::now(), pts));
                gst::PadProbeReturn::Ok
            });
        pipeline.set_state(gst::State::Playing).unwrap();
        let ended = pipeline
            .bus()
            .unwrap()
            .timed_pop_filtered(
                gst::ClockTime::from_nseconds((seconds * 1e9) as u64),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .is_some_and(|m| m.type_() == gst::MessageType::Eos);
        pipeline.set_state(gst::State::Null).unwrap();
        let times = times.lock().unwrap();
        assert!(
            times.windows(2).all(|w| w[0].1 < w[1].1),
            "timestamps must rise"
        );
        let gaps = times
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).as_secs_f64() * 1000.0)
            .collect();
        (gaps, ended)
    }

    #[test]
    fn a_screen_that_hardly_changes_is_sent_at_the_full_rate_and_evenly() {
        // Two real frames a second, as from a still desktop.
        let (mut gaps, _) = gaps(2, -1, 3.0);
        assert!(gaps.len() > 60, "only {} frames in 3 s", gaps.len());
        gaps.sort_by(f64::total_cmp);
        let (median, few) = (gaps[gaps.len() / 2], gaps[gaps.len() / 10]);
        assert!((25.0..45.0).contains(&median), "median gap {median} ms");
        assert!(few > 10.0, "frames come in bursts: {few} ms apart");
    }

    #[test]
    fn a_fast_source_is_brought_down_to_the_rate() {
        let (gaps, _) = gaps(120, -1, 2.0);
        assert!(
            (45..70).contains(&gaps.len()),
            "{} frames in 2 s",
            gaps.len()
        );
    }

    /// A shared window that is closed must still end the cast.
    #[test]
    fn the_end_of_the_source_is_passed_on() {
        assert!(gaps(30, 15, 5.0).1, "no end of stream");
    }

    #[test]
    fn the_thread_ends_with_the_pipeline() {
        gst::init().unwrap();
        let (into, out) = steady_rate(30).unwrap();
        let weak = out.downgrade();
        drop((into, out));
        std::thread::sleep(Duration::from_millis(500));
        assert!(weak.upgrade().is_none());
    }
}
