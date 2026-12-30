//! Tier 2: the real caption tap of a real `ReceiverPipeline`, fed by a real
//! in-process WebRTC loopback (`audiotestsrc` -> Opus -> `webrtcbin` x2), with
//! a recording engine behind the hub. Needs GStreamer and the `nice` plugin,
//! like `crates/media/openplay-pipeline/tests/caption_tap.rs`.
//!
//! What it can catch: the hub not setting the tap (no samples reach the
//! engine), a valve left open after toggling off, and silence reaching the
//! engine through the real path.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use openplay_captions::{CaptionEngine, EngineError, Segment, SAMPLE_RATE};
use openplay_pipeline::{
    ReceiverPipeline, Role, SdpKind, SoundSenderPipeline, WebRtcEvent, WebRtcPeer,
};
use openplay_signaling::ConnectionId;
use tokio::sync::mpsc;

use crate::captions::{CaptionHub, CaptionProvider, CaptionUnavailable, Phase, RunnerConfig};
use crate::net::Tile;

const DEADLINE: Duration = Duration::from_secs(20);
/// How long the engine is given to receive audio once sound plays.
const WINDOW: Duration = Duration::from_secs(3);

struct Recorder {
    fed: Arc<Mutex<Vec<f32>>>,
}

impl CaptionEngine for Recorder {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError> {
        self.fed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(pcm);
        Ok(Vec::new())
    }
}

struct RecorderProvider {
    fed: Arc<Mutex<Vec<f32>>>,
}

impl CaptionProvider for RecorderProvider {
    fn start(&self) -> Result<Box<dyn CaptionEngine>, CaptionUnavailable> {
        Ok(Box::new(Recorder {
            fed: Arc::clone(&self.fed),
        }))
    }
}

struct Outcome {
    fed: Vec<f32>,
    valve_open_while_on: bool,
    valve_open_after_off: bool,
    on: bool,
}

async fn run(tone_volume: f64) -> Outcome {
    gst::init().expect("GStreamer init");
    assert!(
        gst::Registry::get().find_plugin("nice").is_some(),
        "the `nice` GStreamer plugin is missing"
    );
    let receiver = ReceiverPipeline::with_frame_handler(Arc::new(|_| {})).expect("receiver");
    let control = receiver.audio_control();
    // The tone must be loud for the energy gate, but nobody should hear it:
    // mute playback. The tap sits before `volume`, so it still gets samples.
    control.set_muted(true);
    let tile = Tile {
        id: ConnectionId::for_test(1),
        sender_name: "loopback".into(),
        connected: true,
        frame: Arc::new(Mutex::new(Default::default())),
        counters: None,
        audio_only: true,
        audio: Some(control.clone()),
        files_only: false,
    };
    let fed = Arc::new(Mutex::new(Vec::new()));
    let config = RunnerConfig {
        window_samples: SAMPLE_RATE / 10,
        hop_samples: SAMPLE_RATE / 10,
        poll: Duration::from_millis(10),
        // Other limits stay default: this test is about the path, not speed.
        ..RunnerConfig::default()
    };
    let mut hub = CaptionHub::with_config(
        Arc::new(RecorderProvider {
            fed: Arc::clone(&fed),
        }),
        Arc::new(|| {}),
        config,
    );
    hub.enable(&tile).expect("captions on");

    let (rx_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);
    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("volume", tone_volume)
        .build()
        .expect("audiotestsrc");
    let sender = SoundSenderPipeline::new(tone).expect("sound sender");
    let (tx_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
    receiver.start().expect("start receiver");
    sender.start().expect("start sender");

    let deadline = Instant::now() + DEADLINE;
    let mut window_end: Option<Instant> = None;
    loop {
        if window_end.is_none() && control.played_bytes() > 0 {
            window_end = Some(Instant::now() + WINDOW);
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
    assert!(control.muted(), "playback must stay muted in this test");
    let valve_open_while_on = control.caption_tap_open();
    let on = hub.state(tile.id).is_some_and(|s| s.phase == Phase::On);
    let seen = fed.lock().unwrap_or_else(|e| e.into_inner()).clone();
    hub.disable(tile.id);
    let valve_open_after_off = control.caption_tap_open();
    let _ = sender.stop();
    let _ = receiver.stop();
    Outcome {
        fed: seen,
        valve_open_while_on,
        valve_open_after_off,
        on,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loud_sound_reaches_the_engine_through_the_real_tap() {
    let out = run(0.8).await;
    assert!(out.on, "captions were not on");
    // Playback was muted the whole time (see `run`), so these samples prove
    // the tap is taken before `volume`.
    assert!(out.valve_open_while_on, "the valve was closed while on");
    assert!(
        !out.valve_open_after_off,
        "toggling off left the valve open"
    );
    let expected = SAMPLE_RATE * WINDOW.as_secs() as usize;
    assert!(
        out.fed.len() > expected / 2 && out.fed.len() <= expected * 13 / 10,
        "expected about {expected} samples at 16 kHz, the engine got {}",
        out.fed.len()
    );
    let peak = out.fed.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.1, "the engine got a flat signal (peak {peak})");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_cast_never_reaches_the_engine() {
    let out = run(0.0).await;
    assert!(out.valve_open_while_on, "the valve was closed while on");
    assert!(
        out.fed.is_empty(),
        "{} silent samples reached the engine",
        out.fed.len()
    );
}
