//! Each pipeline builds, runs on a test source, stops cleanly and is freed.
//!
//! The sender-side constructors always create `pipewiresrc` (see
//! `build_capture_element` in `src/encoder.rs`), and there is no seam to give
//! them another source. So these tests build the real pipeline, then replace
//! the capture element in the built graph with `videotestsrc`, which leaves
//! every other element (convert, rate, encoder, payloader, sinks) the
//! production one. The constructors never touch PipeWire, so a bogus fd is
//! enough to build them. Linux only, as `CaptureConfig::new` takes PipeWire
//! arguments there.
#![cfg(target_os = "linux")]

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{
    AirPlaySenderPipeline, CaptureConfig, EncoderType, MiracastSenderPipeline, ReceiverPipeline,
    SenderPipeline,
};

const WAIT: Duration = Duration::from_secs(10);

/// Skips (returns false) only when a required plugin is truly absent.
fn have(factories: &[&str]) -> bool {
    openplay_pipeline::init().unwrap();
    for f in factories {
        if gst::ElementFactory::find(f).is_none() {
            eprintln!("SKIP: GStreamer element `{f}` is not installed");
            return false;
        }
    }
    true
}

fn require_nice() {
    openplay_pipeline::init().unwrap();
    assert!(
        gst::Registry::get().find_plugin("nice").is_some(),
        "the `nice` GStreamer plugin is required for WebRTC (gstreamer1.0-nice)"
    );
}

fn capture() -> CaptureConfig {
    CaptureConfig::new(-1, 0, 320, 240, 15)
}

/// Replaces `pipewiresrc` with a live `videotestsrc` feeding the same peer.
fn swap_capture_for_test_source(pipeline: &gst::Pipeline) {
    let src = pipeline
        .iterate_elements()
        .into_iter()
        .flatten()
        .find(|e| e.factory().is_some_and(|f| f.name() == "pipewiresrc"))
        .expect("pipeline has a pipewiresrc");
    let peer = src
        .static_pad("src")
        .unwrap()
        .peer()
        .expect("src is linked");
    src.set_state(gst::State::Null).unwrap();
    pipeline.remove(&src).unwrap();
    let test = gst::ElementFactory::make("videotestsrc")
        .property("is-live", true)
        .build()
        .unwrap();
    pipeline.add(&test).unwrap();
    test.static_pad("src").unwrap().link(&peer).unwrap();
}

/// The pipeline reaches `target` and no error is on the bus.
fn reach(pipeline: &gst::Pipeline, target: gst::State) {
    pipeline.set_state(target).expect("state change accepted");
    let (res, current, _) = pipeline.state(gst::ClockTime::from_seconds(10));
    res.expect("state change completed");
    assert_eq!(current, target);
    assert_no_bus_error(pipeline);
}

fn assert_no_bus_error(pipeline: &gst::Pipeline) {
    let bus = pipeline.bus().unwrap();
    while let Some(msg) = bus.pop() {
        if let gst::MessageView::Error(e) = msg.view() {
            panic!("pipeline error: {} ({:?})", e.error(), e.debug());
        }
    }
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

/// After the owner is dropped nothing else holds the pipeline.
fn assert_freed(weak: gst::glib::WeakRef<gst::Pipeline>) {
    wait_until("the pipeline to be freed", || weak.upgrade().is_none());
}

fn assert_null(pipeline: &gst::Pipeline) {
    let (res, current, _) = pipeline.state(gst::ClockTime::from_seconds(10));
    res.unwrap();
    assert_eq!(current, gst::State::Null);
}

#[test]
fn sender_pipeline_runs_on_test_source_and_stops_cleanly() {
    require_nice();
    if !have(&["x264enc", "videotestsrc", "rtph264pay", "pipewiresrc"]) {
        return;
    }
    let p = SenderPipeline::new(&capture(), EncoderType::X264, 1000).unwrap();
    swap_capture_for_test_source(p.pipeline());
    let weak = p.pipeline().downgrade();
    p.start().unwrap();
    let counters = p.counters();
    wait_until("an encoded frame", || counters.frames() > 0);
    assert!(counters.video_bytes() > 0);
    assert_no_bus_error(p.pipeline());
    p.stop().unwrap();
    assert_null(p.pipeline());
    assert_no_bus_error(p.pipeline());
    drop(p);
    assert_freed(weak);
}

#[test]
fn sender_pipeline_builds_and_drops_without_starting() {
    require_nice();
    if !have(&["x264enc", "rtph264pay", "pipewiresrc"]) {
        return;
    }
    let p = SenderPipeline::new(&capture(), EncoderType::X264, 1000).unwrap();
    assert_eq!(p.encoder_type(), EncoderType::X264);
    // Stopping a pipeline that never ran is not an error.
    p.stop().unwrap();
    let weak = p.pipeline().downgrade();
    drop(p);
    assert_freed(weak);
}

#[test]
fn airplay_sender_pipeline_delivers_byte_stream_and_stops_cleanly() {
    if !have(&["x264enc", "videotestsrc", "h264parse", "pipewiresrc"]) {
        return;
    }
    let p = AirPlaySenderPipeline::new(&capture(), EncoderType::X264, 1000).unwrap();
    swap_capture_for_test_source(p.pipeline());
    let weak = p.pipeline().downgrade();
    p.start().unwrap();
    let sample = p
        .appsink()
        .try_pull_sample(gst::ClockTime::from_seconds(10))
        .expect("a first encoded access unit");
    let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
    assert_eq!(s.name().as_str(), "video/x-h264");
    assert_eq!(s.get::<&str>("stream-format").unwrap(), "byte-stream");
    assert!(sample.buffer().unwrap().size() > 0);
    assert_no_bus_error(p.pipeline());
    p.stop().unwrap();
    assert_null(p.pipeline());
    assert_no_bus_error(p.pipeline());
    drop(p);
    assert_freed(weak);
}

#[test]
fn miracast_sender_pipeline_sends_rtp_ts_over_udp_and_stops_cleanly() {
    if !have(&[
        "x264enc",
        "videotestsrc",
        "h264parse",
        "mpegtsmux",
        "rtpmp2tpay",
        "udpsink",
        "pipewiresrc",
    ]) {
        return;
    }
    let sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    sink.set_read_timeout(Some(WAIT)).unwrap();
    let port = sink.local_addr().unwrap().port();
    let p = MiracastSenderPipeline::new(&capture(), EncoderType::X264, 1000, "127.0.0.1", port)
        .unwrap();
    swap_capture_for_test_source(p.pipeline());
    let weak = p.pipeline().downgrade();
    p.start().unwrap();
    let mut buf = [0u8; 2048];
    let n = sink.recv(&mut buf).expect("an RTP packet on the sink port");
    // 12-byte RTP header, version 2, payload type 33 (MP2T), then TS packets
    // that start with the 0x47 sync byte.
    assert!(n > 12 + 188, "short packet: {n}");
    assert_eq!(buf[0] >> 6, 2, "RTP version");
    assert_eq!(buf[1] & 0x7f, 33, "payload type MP2T");
    assert_eq!(buf[12], 0x47, "TS sync byte");
    assert_no_bus_error(p.pipeline());
    p.stop().unwrap();
    assert_null(p.pipeline());
    assert_no_bus_error(p.pipeline());
    drop(p);
    assert_freed(weak);
}

#[test]
fn miracast_sender_pipeline_applies_the_negotiated_size_and_framerate() {
    if !have(&[
        "x264enc",
        "videoscale",
        "mpegtsmux",
        "rtpmp2tpay",
        "udpsink",
        "pipewiresrc",
    ]) {
        return;
    }
    let p = MiracastSenderPipeline::new_negotiated(
        &capture(),
        EncoderType::X264,
        1000,
        "127.0.0.1",
        9,
        Some((1280, 720, 30)),
    )
    .unwrap();
    let caps: String = p
        .pipeline()
        .iterate_elements()
        .into_iter()
        .flatten()
        .filter(|e| e.factory().is_some_and(|f| f.name() == "capsfilter"))
        .map(|e| e.property::<gst::Caps>("caps").to_string())
        .collect();
    assert!(caps.contains("width=(int)1280"), "{caps}");
    assert!(caps.contains("height=(int)720"), "{caps}");
    assert!(caps.contains("framerate=(fraction)30/1"), "{caps}");
}

#[test]
fn receiver_pipeline_starts_idle_and_stops_cleanly() {
    require_nice();
    let p = ReceiverPipeline::new().unwrap();
    let weak = p.pipeline().downgrade();
    reach(p.pipeline(), gst::State::Playing);
    p.stop().unwrap();
    assert_null(p.pipeline());
    assert_no_bus_error(p.pipeline());
    // Stopping twice is harmless.
    p.stop().unwrap();
    drop(p);
    assert_freed(weak);
}

#[test]
fn receiver_pipeline_start_and_drop_without_stop_frees_it() {
    require_nice();
    let p = ReceiverPipeline::new().unwrap();
    p.start().unwrap();
    let weak = p.pipeline().downgrade();
    drop(p); // Drop sets Null.
    assert_freed(weak);
}
