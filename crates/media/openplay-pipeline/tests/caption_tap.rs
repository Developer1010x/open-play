//! The caption tap of the receiver's audio chain, over a real in-process
//! WebRTC loopback: `audiotestsrc` -> Opus -> `webrtcbin` x2 -> receiver.
//!
//! What these tests can catch:
//! - a valve which is open by default (the "no tap" case gets samples);
//! - a tap of the wrong rate or channel count (the sample count is off);
//! - a tap queue which is not leaky (a slow callback stalls playback).
//!
//! Needs GStreamer and the `nice` plugin, like `webrtc_loopback.rs`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gstreamer as gst;
use openplay_pipeline::{
    ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, WebRtcEvent, WebRtcPeer,
};
use tokio::sync::mpsc;

const DEADLINE: Duration = Duration::from_secs(20);
/// How long the tap is observed once sound plays.
const WINDOW: Duration = Duration::from_secs(4);

enum Tap {
    None,
    Fast,
    /// Sleeps this long in every call.
    Slow(Duration),
}

struct Outcome {
    samples: u64,
    calls: u64,
    played_bytes: u64,
    /// Valve state read from the element once sound plays.
    valve_open: bool,
    /// Valve state after the tap was cleared again.
    valve_open_after_clear: bool,
}

async fn run(tap: Tap) -> Outcome {
    gst::init().expect("GStreamer init");
    let nice = gst::Registry::get().find_plugin("nice").is_some();
    assert!(nice, "the `nice` GStreamer plugin is missing");

    let receiver = ReceiverPipeline::with_frame_handler(Arc::new(|_| {})).expect("receiver");
    let control = receiver.audio_control();
    let samples = Arc::new(AtomicU64::new(0));
    let calls = Arc::new(AtomicU64::new(0));
    let (s, c) = (Arc::clone(&samples), Arc::clone(&calls));
    match tap {
        Tap::None => {}
        Tap::Fast => control.set_caption_tap(Some(Box::new(move |pcm| {
            s.fetch_add(pcm.len() as u64, Ordering::Relaxed);
            c.fetch_add(1, Ordering::Relaxed);
        }))),
        Tap::Slow(pause) => control.set_caption_tap(Some(Box::new(move |pcm| {
            s.fetch_add(pcm.len() as u64, Ordering::Relaxed);
            c.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(pause);
        }))),
    }
    let (rx_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);

    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("volume", 0.0f64)
        .build()
        .expect("audiotestsrc");
    let sender = SoundSenderPipeline::new(tone).expect("sound sender");
    let (tx_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
    receiver.start().expect("start receiver");
    sender.start().expect("start sender");

    // Negotiate until sound reaches the playback branch, then observe a window.
    let deadline = Instant::now() + DEADLINE;
    let mut window_end: Option<Instant> = None;
    let (mut samples_at_start, mut calls_at_start, mut played_at_start) = (0, 0, 0);
    loop {
        if window_end.is_none() && control.played_bytes() > 0 {
            window_end = Some(Instant::now() + WINDOW);
            samples_at_start = samples.load(Ordering::Relaxed);
            calls_at_start = calls.load(Ordering::Relaxed);
            played_at_start = control.played_bytes();
        }
        match window_end {
            Some(end) if Instant::now() >= end => break,
            None if Instant::now() >= deadline => panic!("no sound within {DEADLINE:?}"),
            _ => {}
        }
        tokio::select! {
            Some(event) = tx_events.recv() => match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    assert_eq!(kind, SdpKind::Offer);
                    receiver_peer.set_remote_description(SdpKind::Offer, &sdp).expect("offer");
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
                    sender_peer.set_remote_description(SdpKind::Answer, &sdp).expect("answer");
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                }
                WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                _ => {}
            },
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    let valve_open = control.caption_tap_open();
    control.set_caption_tap(None);
    let valve_open_after_clear = control.caption_tap_open();
    let outcome = Outcome {
        valve_open,
        valve_open_after_clear,
        samples: samples.load(Ordering::Relaxed) - samples_at_start,
        calls: calls.load(Ordering::Relaxed) - calls_at_start,
        played_bytes: control.played_bytes() - played_at_start,
    };
    let _ = sender.stop();
    let _ = receiver.stop();
    outcome
}

/// Playback runs at a real-time rate. Opus decodes to at least 48 kHz mono
/// 16-bit (96000 bytes a second), so half of a quarter of that over the window
/// is a floor which a stalled branch cannot reach.
fn playback_floor() -> u64 {
    (WINDOW.as_secs() * 96_000) / 4
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tap_gets_mono_16khz_samples_and_playback_continues() {
    let out = run(Tap::Fast).await;
    let expected = 16_000 * WINDOW.as_secs();
    assert!(
        out.samples > expected * 6 / 10 && out.samples < expected * 13 / 10,
        "expected about {expected} samples at 16 kHz mono, got {} (played {})",
        out.samples,
        out.played_bytes
    );
    assert!(out.valve_open, "the valve is closed with a tap set");
    assert!(
        !out.valve_open_after_clear,
        "clearing the tap left the valve open"
    );
    assert!(
        out.played_bytes > playback_floor(),
        "playback advanced only {} bytes",
        out.played_bytes
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_tap_means_valve_closed_and_no_samples() {
    let out = run(Tap::None).await;
    assert!(!out.valve_open, "the valve is open with no tap set");
    assert_eq!(out.samples, 0, "a closed valve let samples through");
    assert_eq!(out.calls, 0);
    assert!(
        out.played_bytes > playback_floor(),
        "playback stalled: {} bytes",
        out.played_bytes
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_tap_does_not_stall_playback() {
    let out = run(Tap::Slow(Duration::from_millis(1500))).await;
    assert!(out.calls >= 1, "the slow tap was never called");
    assert!(
        out.played_bytes > playback_floor(),
        "a slow tap stalled playback: {} bytes",
        out.played_bytes
    );
}
