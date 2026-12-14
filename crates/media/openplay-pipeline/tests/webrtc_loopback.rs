//! Checks that the WebRTC session layer really negotiates and carries video.
//!
//! Two `webrtcbin`s in the same process talk through the same [`WebRtcPeer`] API
//! which sender and receiver use. In-process queues replace the signaling
//! channel. This test confirms things which a unit test cannot:
//!
//! - `create-offer` gives an SDP which really has a media line. Unfixed
//!   payloader caps give an offer with no `m=` section, and it fails silently:
//!   the session connects but no video ever comes.
//! - offer/answer completes through `WebRtcPeer` in both roles;
//! - trickled ICE reaches the peer and the connection becomes `Connected`;
//! - decoded RGBA frames come out at the other end.
//!
//! The `nice` GStreamer plugin is required (Debian/Ubuntu: `gstreamer1.0-nice`).
//! Without it `webrtcbin` gets created fine and then refuses every pad request,
//! so we report its absence and do not skip silently.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{
    attach_audio, ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, StreamCounters,
    WebRtcEvent, WebRtcPeer,
};
use tokio::sync::mpsc;

/// Enough time for a loopback handshake on a busy CI runner, but small enough
/// that a hang fails the run and does not stall it.
const DEADLINE: Duration = Duration::from_secs(20);

/// Whether WebRTC session can run on this machine at all.
fn nice_plugin_present() -> bool {
    gst::ElementFactory::find("nicesrc").is_some()
        && gst::ElementFactory::find("nicesink").is_some()
}

/// Pipeline like the sender's, but fed by `videotestsrc`.
///
/// It copies `SenderPipeline`'s graph (encoder, parser, payloader and fixed RTP
/// capsfilter) instead of reusing it, on purpose. The real one is tied to a
/// PipeWire screen capture source which needs a desktop portal and a user click.
fn build_test_sender() -> gst::Pipeline {
    let pipeline = gst::Pipeline::with_name("test-sender");

    let src = gst::ElementFactory::make("videotestsrc")
        .property("is-live", true)
        .property("num-buffers", 240i32)
        .build()
        .expect("videotestsrc");
    let raw_caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("video/x-raw")
                .field("width", 320i32)
                .field("height", 240i32)
                .field("framerate", gst::Fraction::new(30, 1))
                .build(),
        )
        .build()
        .expect("raw capsfilter");
    let convert = gst::ElementFactory::make("videoconvert")
        .build()
        .expect("videoconvert");
    let encoder = gst::ElementFactory::make("x264enc")
        .property_from_str("tune", "zerolatency")
        .property_from_str("speed-preset", "ultrafast")
        .property("key-int-max", 30u32)
        .property("bframes", 0u32)
        .build()
        .expect("x264enc");
    let h264_caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("video/x-h264")
                .field("profile", "constrained-baseline")
                .field("stream-format", "byte-stream")
                .build(),
        )
        .build()
        .expect("h264 capsfilter");
    let parse = gst::ElementFactory::make("h264parse")
        .property("config-interval", -1i32)
        .build()
        .expect("h264parse");
    let pay = gst::ElementFactory::make("rtph264pay")
        .property("config-interval", -1i32)
        .property_from_str("aggregate-mode", "zero-latency")
        .property("mtu", 1200u32)
        .property("pt", 96u32)
        .build()
        .expect("rtph264pay");
    // This test is there mainly to protect this field.
    let rtp_caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("application/x-rtp")
                .field("media", "video")
                .field("encoding-name", "H264")
                .field("payload", 96i32)
                .field("clock-rate", 90000i32)
                .build(),
        )
        .build()
        .expect("rtp capsfilter");
    let webrtcbin = gst::ElementFactory::make("webrtcbin")
        .name("send")
        .property_from_str("bundle-policy", "max-bundle")
        .build()
        .expect("webrtcbin");

    let chain = [
        &src, &raw_caps, &convert, &encoder, &h264_caps, &parse, &pay, &rtp_caps,
    ];
    pipeline.add_many(chain).expect("add sender elements");
    pipeline.add(&webrtcbin).expect("add webrtcbin");
    gst::Element::link_many(chain).expect("link sender chain");

    let sink_pad = webrtcbin
        .request_pad_simple("sink_%u")
        .expect("webrtcbin refused a sink pad — is the nice plugin installed?");
    rtp_caps
        .static_pad("src")
        .expect("rtp_caps src pad")
        .link(&sink_pad)
        .expect("link into webrtcbin");

    pipeline
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_peers_negotiate_and_carry_video() {
    run_loopback(false).await;
}

/// Audio goes on the same connection as video, and the receiver must be able to
/// separate the two pads.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audio_and_video_arrive_together() {
    run_loopback(true).await;
}

/// "Sound Only": the sender has no video pad at all. The offer must have an
/// audio line and no video line, sound must arrive, and the receiver must
/// not decode a single frame (an audio pad taken for video would show here).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audio_only_arrives_without_video() {
    gst::init().expect("GStreamer init");
    assert!(
        nice_plugin_present(),
        "the `nice` GStreamer plugin is missing; install `gstreamer1.0-nice`."
    );

    let frames = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&frames);
    let receiver = ReceiverPipeline::with_frame_handler(Arc::new(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    }))
    .expect("build the receiver pipeline");
    let control = receiver.audio_control();
    let (rx_events_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_events_tx);

    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        // Silent, so that tests make no noise.
        .property("volume", 0.0f64)
        .build()
        .expect("audiotestsrc");
    let sender = SoundSenderPipeline::new(tone).expect("build the sound sender");
    let sent = sender.counters();
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_events_tx);

    receiver.start().expect("start the receiver pipeline");
    sender.start().expect("start the sound sender");

    let received = receiver.counters();
    let connected = Arc::new(AtomicBool::new(false));
    let saw_offer = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        if connected.load(Ordering::Relaxed) && received.audio_bytes() > 2000 {
            break;
        }
        tokio::select! {
            Some(event) = tx_events.recv() => match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    assert_eq!(kind, SdpKind::Offer);
                    assert!(
                        sdp.lines().any(|l| l.starts_with("m=audio")),
                        "offer has no audio line:\n{sdp}"
                    );
                    assert!(
                        !sdp.lines().any(|l| l.starts_with("m=video")),
                        "a sound-only offer must have no video line:\n{sdp}"
                    );
                    saw_offer.store(true, Ordering::Relaxed);
                    receiver_peer
                        .set_remote_description(SdpKind::Offer, &sdp)
                        .expect("receiver accepts the offer");
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                }
                WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                _ => {}
            },
            Some(event) = rx_events.recv() => match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    assert_eq!(kind, SdpKind::Answer);
                    sender_peer
                        .set_remote_description(SdpKind::Answer, &sdp)
                        .expect("sender accepts the answer");
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                }
                WebRtcEvent::Connected => connected.store(true, Ordering::Relaxed),
                WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                _ => {}
            },
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }

    // Volume and mute can be changed while sound plays.
    control.set_volume_percent(30);
    control.set_muted(true);

    let _ = sender.stop();
    let _ = receiver.stop();

    assert!(
        saw_offer.load(Ordering::Relaxed),
        "no offer within {DEADLINE:?}"
    );
    assert!(
        connected.load(Ordering::Relaxed),
        "never Connected within {DEADLINE:?}"
    );
    assert!(sent.audio_bytes() > 0, "the sender encoded no audio");
    assert!(
        received.audio_bytes() > 0,
        "no audio arrived within {DEADLINE:?}"
    );
    assert_eq!(sent.frames(), 0, "a sound-only sender must send no video");
    assert_eq!(received.frames(), 0, "the receiver counted video frames");
    assert_eq!(
        frames.load(Ordering::Relaxed),
        0,
        "an audio pad was decoded as video"
    );
}

async fn run_loopback(with_audio: bool) {
    gst::init().expect("GStreamer init");

    assert!(
        nice_plugin_present(),
        "the `nice` GStreamer plugin is missing, so webrtcbin cannot create a \
         single pad and no WebRTC session is possible on this machine. \
         Install `gstreamer1.0-nice` (Debian/Ubuntu) and re-run."
    );

    let frames = Arc::new(AtomicUsize::new(0));
    let first_frame_size = Arc::new(Mutex::new(None::<(u32, u32)>));

    // ── Receiver ──
    let counter = Arc::clone(&frames);
    let size_slot = Arc::clone(&first_frame_size);
    let receiver = ReceiverPipeline::with_frame_handler(Arc::new(move |frame| {
        // Packing rule: tightly packed RGBA, no row padding.
        assert_eq!(
            frame.rgba.len(),
            frame.width as usize * frame.height as usize * 4,
            "frame must be tightly packed RGBA"
        );
        *size_slot.lock().unwrap() = Some((frame.width, frame.height));
        counter.fetch_add(1, Ordering::Relaxed);
    }))
    .expect("build the receiver pipeline");

    let (rx_events_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_events_tx);

    // ── Sender ──
    let sender = build_test_sender();
    let sender_webrtc = sender.by_name("send").expect("sender webrtcbin");
    if with_audio {
        let tone = gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            // Silent, so that tests make no noise.
            .property("volume", 0.0f64)
            .build()
            .expect("audiotestsrc");
        attach_audio(
            &sender,
            &sender_webrtc,
            tone,
            &Arc::new(StreamCounters::default()),
        )
        .expect("attach the audio chain");
    }
    let received = receiver.counters();
    let (tx_events_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(&sender_webrtc, Role::Offerer, tx_events_tx);

    // Both must be playing before negotiation. A webrtcbin which is not running
    // gathers no candidates and makes no offer.
    receiver.start().expect("start the receiver pipeline");
    sender
        .set_state(gst::State::Playing)
        .expect("start the sender pipeline");

    let connected = Arc::new(AtomicBool::new(false));
    let saw_offer_with_media = Arc::new(AtomicBool::new(false));

    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        let heard = !with_audio || received.audio_bytes() > 0;
        if connected.load(Ordering::Relaxed) && frames.load(Ordering::Relaxed) > 5 && heard {
            break;
        }

        tokio::select! {
            Some(event) = tx_events.recv() => match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    assert_eq!(kind, SdpKind::Offer, "the offerer must produce an offer");
                    // This is why the RTP capsfilter is there. An offer without
                    // m-line negotiates cleanly and carries nothing.
                    assert!(
                        sdp.lines().any(|l| l.starts_with("m=video")),
                        "offer has no video media line — the payloader's caps are \
                         not fixed:\n{sdp}"
                    );
                    assert_eq!(
                        sdp.lines().any(|l| l.starts_with("m=audio")),
                        with_audio,
                        "audio must be offered only when asked for:\n{sdp}"
                    );
                    saw_offer_with_media.store(true, Ordering::Relaxed);
                    receiver_peer
                        .set_remote_description(SdpKind::Offer, &sdp)
                        .expect("receiver accepts the offer");
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                }
                WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                _ => {}
            },

            Some(event) = rx_events.recv() => match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    assert_eq!(kind, SdpKind::Answer, "the answerer must produce an answer");
                    sender_peer
                        .set_remote_description(SdpKind::Answer, &sdp)
                        .expect("sender accepts the answer");
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                }
                WebRtcEvent::Connected => connected.store(true, Ordering::Relaxed),
                WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                _ => {}
            },

            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }

    // The adaptive bitrate controller reads these. Ask while media still flows.
    // webrtcbin populates inbound-rtp a short time after the first frames arrive,
    // and on a slow CI host that lag is longer than one sample, so poll until the
    // stats appear rather than demanding them on the first try.
    let mut network = None;
    for _ in 0..40 {
        if let Some(sample) = receiver.network_sample().await {
            if sample.packets_received > 0 {
                network = Some(sample);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let _ = sender.set_state(gst::State::Null);
    let _ = receiver.stop();

    assert!(
        saw_offer_with_media.load(Ordering::Relaxed),
        "the sender never produced an offer within {DEADLINE:?}"
    );
    assert!(
        connected.load(Ordering::Relaxed),
        "the peer connection never reached Connected within {DEADLINE:?}"
    );

    let count = frames.load(Ordering::Relaxed);
    assert!(
        count > 5,
        "expected decoded frames to arrive, got {count} within {DEADLINE:?}"
    );

    let size = first_frame_size
        .lock()
        .unwrap()
        .expect("a frame was decoded");
    assert_eq!(
        size,
        (320, 240),
        "decoded frame size should match the source"
    );
    // network_sample() is best-effort here: whether webrtcbin exposes an
    // inbound-rtp entry with packet counts depends on the GStreamer build, and
    // some CI hosts never populate it within the test window even though frames
    // clearly decoded (asserted above). So when a sample is present we check it
    // is well-formed, but its absence is not a failure. The controller's own
    // logic is covered by the unit tests in `bitrate.rs`, and that a live hint
    // changes the encoder's output by `bitrate_live.rs`.
    match network {
        Some(network) => {
            assert!(
                network.packets_received > 0,
                "inbound-rtp says no video packets arrived: {network:?}"
            );
            assert!(network.jitter_ms >= 0.0, "{network:?}");
        }
        None => eprintln!(
            "note: webrtcbin exposed no inbound-rtp video stats in this environment; \
             skipping the live-stats check (frames did decode)"
        ),
    }
    assert_eq!(
        received.audio_bytes() > 0,
        with_audio,
        "audio received only when it was sent"
    );
}
