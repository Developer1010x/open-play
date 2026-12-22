//! The AirPlay receive pipeline decodes Annex B access units, one per push,
//! into RGBA frames of the right size. The units come from x264 here, as
//! `openplay-airplay-rx` hands them over: SPS and PPS once, in front of the
//! first keyframe only (later keyframes get them from the pipeline's cache).

use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use openplay_pipeline::{
    AirPlayReceiverPipeline, PipelineError, Pushed, VideoFrame, MAX_QUEUED_FRAMES,
};

/// `count` access units of a test picture, Annex B, a keyframe every 10.
/// 8-bit 4:2:0, as an iPhone sends: left to choose, x264 on Linux picks High
/// 4:4:4 10-bit, which VA-API's decoder refuses (not-negotiated). SPS and PPS
/// are left only in the first unit, as a sender sends them once.
fn encoded(count: u32, width: u32, height: u32) -> Vec<Vec<u8>> {
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers={count} \
         ! video/x-raw,format=I420,width={width},height={height},framerate=30/1 \
         ! x264enc tune=zerolatency key-int-max=10 ! h264parse config-interval=-1 \
         ! video/x-h264,stream-format=byte-stream,alignment=au ! appsink name=out sync=false"
    ))
    .expect("x264enc, videotestsrc and h264parse are installed")
    .downcast::<gst::Pipeline>()
    .unwrap();
    let sink = pipeline
        .by_name("out")
        .unwrap()
        .downcast::<gst_app::AppSink>()
        .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut out = Vec::new();
    while let Ok(sample) = sink.pull_sample() {
        let map = sample.buffer().unwrap().map_readable().unwrap();
        out.push(map.as_slice().to_vec());
    }
    pipeline.set_state(gst::State::Null).unwrap();
    for au in out.iter_mut().skip(1) {
        *au = strip_parameters(au);
    }
    out
}

/// Offsets of the 4-byte start codes.
fn starts(au: &[u8]) -> Vec<usize> {
    (0..au.len().saturating_sub(4))
        .filter(|&i| au[i..i + 4] == [0, 0, 0, 1])
        .collect()
}

/// The unit without its SPS (7) and PPS (8) NAL units.
fn strip_parameters(au: &[u8]) -> Vec<u8> {
    let mut s = starts(au);
    s.push(au.len());
    let mut out = Vec::new();
    for w in s.windows(2) {
        let nal = &au[w[0]..w[1]];
        if !matches!(nal[4] & 0x1f, 7 | 8) {
            out.extend_from_slice(nal);
        }
    }
    out
}

fn is_idr(au: &[u8]) -> bool {
    starts(au).iter().any(|&i| au[i + 4] & 0x1f == 5)
}

type Frames = Arc<Mutex<Vec<VideoFrame>>>;

fn collector() -> (Frames, openplay_pipeline::FrameHandler) {
    let frames: Frames = Arc::default();
    let seen = frames.clone();
    (frames, Arc::new(move |f| seen.lock().unwrap().push(f)))
}

fn wait_until(mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Push with a short pause each, as frames arrive from a sender.
fn feed(p: &mut AirPlayReceiverPipeline, units: &[Vec<u8>]) -> Vec<Pushed> {
    units
        .iter()
        .map(|u| {
            std::thread::sleep(Duration::from_millis(15));
            p.push(u.clone(), false).unwrap()
        })
        .collect()
}

#[test]
fn access_units_come_out_as_rgba_frames() {
    openplay_pipeline::init().unwrap();
    let units = encoded(30, 320, 240);
    assert!(is_idr(&units[10]), "a keyframe every 10");
    let (frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::new(on_frame).unwrap();
    p.start().unwrap();
    feed(&mut p, &units);
    assert!(
        wait_until(|| frames.lock().unwrap().len() >= 20),
        "too few frames decoded"
    );
    p.stop().unwrap();
    let frames = frames.lock().unwrap();
    assert_eq!((frames[0].width, frames[0].height), (320, 240));
    assert_eq!(frames[0].rgba.len(), 320 * 240 * 4);
}

#[test]
fn a_full_queue_drops_until_the_next_keyframe_and_the_picture_recovers() {
    openplay_pipeline::init().unwrap();
    let units = encoded(30, 320, 240);
    let (frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::new(on_frame).unwrap();
    // Paused: a live source does not stream, so the queue fills up as if
    // the decoder were stuck.
    p.pipeline().set_state(gst::State::Paused).unwrap();
    let n = MAX_QUEUED_FRAMES as usize;
    let got: Vec<Pushed> = units[..=n]
        .iter()
        .map(|u| p.push(u.clone(), false).unwrap())
        .collect();
    assert!(got[..n].iter().all(|r| *r == Pushed::Queued), "{got:?}");
    assert_eq!(got[n], Pushed::Dropped, "{got:?}");
    p.start().unwrap();
    // The queue drains (a decoder may hold a few frames back until more
    // input comes).
    let src = p.pipeline().by_name("airplay_video_src").unwrap();
    assert!(
        wait_until(|| !frames.lock().unwrap().is_empty()
            && src.property::<u64>("current-level-buffers") == 0),
        "the queued frames"
    );
    // The queue is empty now; still nothing until the keyframe at 10.
    let got = feed(&mut p, &units[n + 1..10]);
    assert!(got.iter().all(|r| *r == Pushed::Dropped), "{got:?}");
    // That keyframe came without SPS and PPS; the cached ones go in front,
    // and the picture comes back.
    let before = frames.lock().unwrap().len();
    let got = feed(&mut p, &units[10..]);
    assert!(got.iter().all(|r| *r == Pushed::Queued), "{got:?}");
    assert!(wait_until(|| frames.lock().unwrap().len() >= before + 15));
}

#[test]
fn a_keyframe_is_queued_even_when_the_queue_is_full() {
    openplay_pipeline::init().unwrap();
    let units = encoded(11, 320, 240);
    let (_frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::new(on_frame).unwrap();
    p.pipeline().set_state(gst::State::Paused).unwrap();
    let got: Vec<Pushed> = units
        .iter()
        .map(|u| p.push(u.clone(), false).unwrap())
        .collect();
    let n = MAX_QUEUED_FRAMES as usize;
    assert!(got[n..10].iter().all(|r| *r == Pushed::Dropped), "{got:?}");
    assert_eq!(got[10], Pushed::Queued, "{got:?}");
}

#[test]
fn the_picture_size_can_change() {
    openplay_pipeline::init().unwrap();
    let (frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::new(on_frame).unwrap();
    p.start().unwrap();
    feed(&mut p, &encoded(15, 320, 240));
    feed(&mut p, &encoded(15, 640, 480));
    assert!(wait_until(|| frames.lock().unwrap().iter().any(|f| (
        f.width, f.height
    ) == (
        640, 480
    ))));
    assert!(frames
        .lock()
        .unwrap()
        .iter()
        .any(|f| (f.width, f.height) == (320, 240)));
}

#[test]
fn teardown_with_frames_queued_does_not_hang() {
    openplay_pipeline::init().unwrap();
    let units = encoded(10, 320, 240);
    let (done_tx, done) = mpsc::channel();
    std::thread::spawn(move || {
        let (_frames, on_frame) = collector();
        let mut p = AirPlayReceiverPipeline::new(on_frame).unwrap();
        p.pipeline().set_state(gst::State::Paused).unwrap();
        for u in &units {
            let _ = p.push(u.clone(), false).unwrap();
        }
        drop(p);
        done_tx.send(()).unwrap();
    });
    done.recv_timeout(Duration::from_secs(10))
        .expect("dropping the pipeline with frames queued hung");
}

/// A decoder that refuses this stream: it takes only 7-pixel-wide H.264, so
/// caps negotiation fails at the first frame (not-negotiated on the bus).
fn refusing_decoder() -> Result<gst::Element, PipelineError> {
    gst::parse::bin_from_description(
        "capsfilter caps=video/x-h264,width=(int)7 ! avdec_h264",
        true,
    )
    .map(|b| b.upcast())
    .map_err(|e| PipelineError::Gstreamer(e.to_string()))
}

#[test]
fn a_refusing_decoder_is_replaced_by_the_software_one() {
    openplay_pipeline::init().unwrap();
    let units = encoded(30, 320, 240);
    let (frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::with_decoders(
        on_frame,
        refusing_decoder().unwrap(),
        Box::new(|| {
            gst::ElementFactory::make("avdec_h264")
                .build()
                .map_err(|e| PipelineError::MissingElement(e.to_string()))
        }),
    )
    .unwrap();
    p.start().unwrap();
    feed(&mut p, &units);
    assert!(
        wait_until(|| !frames.lock().unwrap().is_empty()),
        "no frame after the fallback"
    );
    assert!(!p.undecodable());
    assert_eq!(frames.lock().unwrap()[0].width, 320);
}

#[test]
fn when_no_decoder_takes_the_stream_it_says_undecodable() {
    openplay_pipeline::init().unwrap();
    let units = encoded(30, 320, 240);
    let (frames, on_frame) = collector();
    let mut p = AirPlayReceiverPipeline::with_decoders(
        on_frame,
        refusing_decoder().unwrap(),
        Box::new(refusing_decoder),
    )
    .unwrap();
    p.start().unwrap();
    let mut got = feed(&mut p, &units);
    // The second failure is read on a later push.
    for _ in 0..50 {
        if p.undecodable() {
            break;
        }
        got.extend(feed(&mut p, &units[..1]));
    }
    assert!(p.undecodable(), "never gave up");
    assert_eq!(*got.last().unwrap(), Pushed::Dropped);
    assert!(frames.lock().unwrap().is_empty());
}
