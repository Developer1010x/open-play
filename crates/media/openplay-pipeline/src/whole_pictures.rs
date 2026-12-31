//! Keeps a picture with a missing part, and every picture built on it, away from the
//! receiver's decoder: after a lost packet nothing is decoded until a whole keyframe.
//!
//! A hardware decoder given a frame whose reference is missing does not stop.
//! It paints what it has: on VA-API a green picture (a surface never written
//! is Y, U and V of zero), or a smeared one. The screen then stays wrong until
//! the next keyframe arrives whole, and on a link that loses a part of every
//! keyframe that is never. So the last good picture stays on the screen
//! instead, and the sender is asked for a keyframe until one arrives.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_video as gst_video;
use tracing::debug;

/// A picture is taken to hold the packet after a hole if it is not later than
/// that packet by more than this. Packets of one frame may differ by a
/// fraction of a millisecond, and two frames are 16 ms apart at least.
const SAME_PICTURE_NS: u64 = 5_000_000;

/// While waiting for a keyframe, it is asked for again this often. The first
/// request may be lost like any other packet.
const ASK_AGAIN: Duration = Duration::from_millis(500);

/// What has been lost and what may be decoded. No GStreamer in here.
#[derive(Debug)]
struct Whole {
    last_seq: Option<u16>,
    /// A packet is missing before a picture that was not judged yet.
    gap: bool,
    /// Time of the first packet after the last hole, if it had one.
    gap_pts: Option<u64>,
    /// Nothing but a keyframe may pass.
    need_key: bool,
}

impl Default for Whole {
    fn default() -> Self {
        Self {
            last_seq: None,
            gap: false,
            gap_pts: None,
            // A cast begins with a keyframe, and nothing can be shown before it.
            need_key: true,
        }
    }
}

impl Whole {
    /// A packet goes to the depayloader. Returns `true` if one before it is missing.
    fn packet(&mut self, seq: u16, pts: Option<u64>) -> bool {
        let gap = self
            .last_seq
            .is_some_and(|last| seq != last.wrapping_add(1));
        self.last_seq = Some(seq);
        if gap {
            self.gap = true;
            self.gap_pts = self.gap_pts.max(pts);
        }
        gap
    }

    /// A picture is about to go to the decoder. Returns `true` if it may.
    fn picture(&mut self, keyframe: bool, pts: Option<u64>) -> bool {
        if self.gap {
            self.need_key = true;
            // Every picture up to the one with the packet after the hole may
            // lack a part. With no times, the next picture is taken to be it.
            let holed = match (pts, self.gap_pts) {
                (Some(picture), Some(packet)) => picture <= packet + SAME_PICTURE_NS,
                _ => {
                    self.gap = false;
                    true
                }
            };
            if holed {
                return false;
            }
            self.gap = false;
            self.gap_pts = None;
        }
        if self.need_key && !keyframe {
            return false;
        }
        self.need_key = false;
        true
    }
}

/// Lets only whole pictures through from `depay` to the decoder after `parse`.
///
/// `depay` must ask for keyframes itself (`request-keyframe`): that request
/// goes out with the loss, and this only repeats it while it waits.
pub(crate) fn pass_whole_pictures_only(depay: &gst::Element, parse: &gst::Element) -> Result<()> {
    let packets = depay
        .static_pad("sink")
        .context("No sink pad on rtph264depay")?;
    let pictures = parse.static_pad("src").context("No src pad on h264parse")?;
    let state = Arc::new(Mutex::new(Whole::default()));

    let seen = Arc::clone(&state);
    let packet = move |buffer: &gst::BufferRef| {
        // The sequence number is bytes 2 and 3 of an RTP packet.
        let mut seq = [0u8; 2];
        if buffer.copy_to_slice(2, &mut seq).is_err() {
            return;
        }
        let pts = buffer.pts().map(gst::ClockTime::nseconds);
        let gap = seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .packet(u16::from_be_bytes(seq), pts);
        if gap {
            debug!("A video packet is missing; holding pictures until a keyframe");
        }
    };
    packets
        .add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, info| {
                match &info.data {
                    Some(gst::PadProbeData::Buffer(buffer)) => packet(buffer),
                    Some(gst::PadProbeData::BufferList(list)) => list.iter().for_each(&packet),
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        )
        .context("Could not watch the video packets")?;

    let asked = Mutex::new(None::<Instant>);
    let ask_through = packets.downgrade();
    pictures
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            let Some(buffer) = info.buffer() else {
                return gst::PadProbeReturn::Ok;
            };
            let keyframe = !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT);
            let pts = buffer.pts().map(gst::ClockTime::nseconds);
            let pass = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .picture(keyframe, pts);
            let mut asked = asked.lock().unwrap_or_else(|e| e.into_inner());
            if pass {
                *asked = None;
                return gst::PadProbeReturn::Ok;
            }
            // The depayloader asked when it saw the loss. Ask again if the
            // keyframe is still not here: the request itself may be lost.
            let now = Instant::now();
            match *asked {
                None => *asked = Some(now),
                Some(at) if now.duration_since(at) >= ASK_AGAIN => {
                    *asked = Some(now);
                    if let Some(pad) = ask_through.upgrade() {
                        pad.push_event(
                            gst_video::UpstreamForceKeyUnitEvent::builder()
                                .all_headers(true)
                                .build(),
                        );
                    }
                }
                Some(_) => {}
            }
            gst::PadProbeReturn::Drop
        })
        .context("Could not watch the pictures before the decoder")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: u64 = 33_000_000;

    /// Sends pictures of `packets` packets each, without those in `lost`, and
    /// returns the numbers of the pictures the decoder got. `keys` are keyframes.
    ///
    /// As in the real chain, a picture is handed on with its last packet, or,
    /// when that one is lost, once the first packet of a later picture is in.
    fn decoded(pictures: u64, packets: u16, lost: &[u16], keys: &[u64]) -> Vec<u64> {
        let mut whole = Whole::default();
        let mut out = Vec::new();
        let mut judge = |whole: &mut Whole, picture: u64| {
            if whole.picture(keys.contains(&picture), Some(picture * FRAME)) {
                out.push(picture);
            }
        };
        let mut pending = None;
        for picture in 0..pictures {
            for i in 0..packets {
                let number = picture as u16 * packets + i;
                if lost.contains(&number) {
                    continue;
                }
                whole.packet(number.wrapping_add(65_530), Some(picture * FRAME));
                if let Some(earlier) = pending.take().filter(|p| *p != picture) {
                    judge(&mut whole, earlier);
                }
                pending = Some(picture);
                if i == packets - 1 {
                    judge(&mut whole, picture);
                    pending = None;
                }
            }
        }
        if let Some(last) = pending {
            judge(&mut whole, last);
        }
        out
    }

    /// Real H.264 in real RTP packets, with some of them taken out, through
    /// the real depayloader and parser. Returns the time of each picture that
    /// lost a packet, and (time, keyframe) of each picture handed on.
    fn through_the_chain(
        lose: impl Fn(usize) -> bool,
        gated: bool,
    ) -> (Vec<u64>, Vec<(u64, bool)>) {
        use gstreamer_app as gst_app;
        gst::init().unwrap();
        let made = gst::parse::launch(
            "videotestsrc num-buffers=120 pattern=snow ! video/x-raw,width=320,height=240,framerate=30/1 \
             ! x264enc tune=zerolatency speed-preset=ultrafast key-int-max=30 bitrate=600 \
             ! rtph264pay mtu=400 config-interval=-1 ! appsink name=out sync=false",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let out = made
            .by_name("out")
            .unwrap()
            .downcast::<gst_app::AppSink>()
            .unwrap();
        made.set_state(gst::State::Playing).unwrap();
        let mut caps = None;
        let mut sent = Vec::new();
        while let Ok(sample) = out.pull_sample() {
            caps = caps.or_else(|| sample.caps().map(|c| c.to_owned()));
            match sample.buffer_list() {
                Some(list) => sent.extend(list.iter().map(|b| b.to_owned())),
                None => sent.extend(sample.buffer_owned()),
            }
        }
        made.set_state(gst::State::Null).unwrap();
        assert!(
            sent.len() > 400,
            "only {} packets to lose some of",
            sent.len()
        );

        let pipeline = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder()
            .caps(&caps.unwrap())
            .format(gst::Format::Time)
            .build();
        let depay = gst::ElementFactory::make("rtph264depay")
            .property("request-keyframe", true)
            .build()
            .unwrap();
        let parse = gst::ElementFactory::make("h264parse").build().unwrap();
        let sink = gst_app::AppSink::builder().sync(false).build();
        let chain = [src.upcast_ref(), &depay, &parse, sink.upcast_ref()];
        pipeline.add_many(chain).unwrap();
        gst::Element::link_many(chain).unwrap();
        if gated {
            pass_whole_pictures_only(&depay, &parse).unwrap();
        }
        pipeline.set_state(gst::State::Playing).unwrap();
        let mut holed = Vec::new();
        for (i, packet) in sent.into_iter().enumerate() {
            if lose(i) {
                holed.extend(packet.pts().map(gst::ClockTime::nseconds));
            } else {
                src.push_buffer(packet).unwrap();
            }
        }
        src.end_of_stream().unwrap();
        let mut handed_on = Vec::new();
        while let Ok(sample) = sink.pull_sample() {
            let buffer = sample.buffer().unwrap();
            let key = !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT);
            handed_on.push((buffer.pts().unwrap().nseconds(), key));
        }
        pipeline.set_state(gst::State::Null).unwrap();
        holed.dedup();
        (holed, handed_on)
    }

    /// Pictures the decoder would get that lack a packet themselves, or that
    /// follow one that does with no keyframe between.
    fn built_on_a_hole(holed: &[u64], handed_on: &[(u64, bool)]) -> usize {
        let mut since_key = 0;
        handed_on
            .iter()
            .filter(|(pts, key)| {
                if *key {
                    since_key = *pts;
                }
                holed.iter().any(|h| (since_key..=*pts).contains(h))
            })
            .count()
    }

    /// The regression test of the green picture: with packets lost from a
    /// keyframe and from ordinary frames, no picture that lacks a part, and
    /// none built on such a one, is handed to the decoder. Without the gate
    /// the same stream hands on dozens of them.
    #[test]
    fn the_decoder_never_gets_a_picture_built_on_a_lost_one() {
        // Ten packets from inside the second keyframe's group, and one
        // packet from the middle of the third group.
        let lose = |i: usize| (150..160).contains(&i) || i == 300;
        let (holed, without) = through_the_chain(lose, false);
        assert!(!holed.is_empty());
        let broken_without = built_on_a_hole(&holed, &without);
        assert!(
            broken_without > 5,
            "the stream does not show the fault: {broken_without} of {}",
            without.len()
        );

        let (holed, with) = through_the_chain(lose, true);
        assert_eq!(built_on_a_hole(&holed, &with), 0, "{holed:?} {with:?}");
        // It does not hold back more than it must: pictures flow again
        // from the next keyframe, and the end of the stream is whole.
        assert!(
            with.len() > 60 && with.len() < without.len(),
            "{}",
            with.len()
        );
        assert!(with.first().unwrap().1, "the first picture is a keyframe");
        assert_eq!(with.last().unwrap().0, without.last().unwrap().0);

        // Nothing lost: nothing held back.
        let (_, all) = through_the_chain(|_| false, true);
        assert_eq!(all.len(), 120);
    }

    #[test]
    fn with_nothing_lost_every_picture_is_decoded() {
        assert_eq!(decoded(6, 4, &[], &[0]), vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn nothing_is_decoded_before_the_first_whole_keyframe() {
        // The stream is joined in the middle: pictures 0 to 2 are not keyframes.
        assert_eq!(decoded(6, 4, &[], &[3]), vec![3, 4, 5]);
        // The tail of the first keyframe is lost: what the laptop saw as green.
        assert_eq!(decoded(6, 4, &[2, 3], &[0, 4]), vec![4, 5]);
    }

    #[test]
    fn a_lost_packet_holds_every_picture_until_a_whole_keyframe() {
        // In the middle of picture 2.
        assert_eq!(decoded(8, 4, &[9], &[0, 5]), vec![0, 1, 5, 6, 7]);
        // The whole of picture 2.
        assert_eq!(decoded(8, 4, &[8, 9, 10, 11], &[0, 5]), vec![0, 1, 5, 6, 7]);
        // The last packet of picture 1: picture 2 has all its packets, but
        // it is built on picture 1.
        assert_eq!(decoded(8, 4, &[7], &[0, 5]), vec![0, 5, 6, 7]);
    }

    #[test]
    fn a_keyframe_with_a_hole_is_not_decoded_either() {
        // Keyframe 3 loses a packet in the middle, keyframe 5 is whole.
        assert_eq!(decoded(8, 4, &[5, 13], &[0, 3, 5]), vec![0, 5, 6, 7]);
        // The hole ends just before keyframe 3. Its start may be what was
        // lost, so it is not trusted; the next one is.
        assert_eq!(decoded(8, 4, &[11], &[0, 3, 5]), vec![0, 1, 5, 6, 7]);
    }

    #[test]
    fn the_sequence_number_may_wrap_and_times_may_be_absent() {
        // `decoded` starts at 65530, so the numbers above wrap already.
        let mut whole = Whole::default();
        assert!(!whole.packet(65_535, None));
        assert!(!whole.packet(0, None));
        assert!(whole.picture(true, None));
        assert!(whole.packet(2, None));
        // With no times the next picture is the one with the hole.
        assert!(!whole.picture(true, None));
        assert!(!whole.picture(false, None));
        assert!(!whole.packet(3, None));
        assert!(whole.picture(true, None));
    }
}
