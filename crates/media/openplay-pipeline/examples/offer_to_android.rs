//! The sender's real WebRTC offer, served to a test peer over plain TCP.
//!
//! The Android A0 spike (#183) needs the offer that `openplay-sender` really
//! makes, answered by libwebrtc on a phone or an emulator. This example builds
//! the sender's own pipeline (`SenderPipeline::with_source`, so the same encoder
//! chain, payloader caps, NACK and keyframe settings), fed by `videotestsrc`
//! instead of the screen, plus the "Share computer sound" branch fed by a silent
//! `audiotestsrc` and the base data channel, as `casting/openplay/session.rs`
//! does. It then speaks the media half of signaling as JSON lines
//! (`SignalingMessage` exactly as on the wire, one per line) over TCP:
//!
//! - out: `sdp_offer`, every `ice_candidate` (with `sdp_mline_index`, no
//!   `sdp_mid`, as the sender sends them), `ice_complete`;
//! - in: `sdp_answer` and `ice_candidate`, each checked with `validate()` first.
//!
//! There is no TLS, no Allow and no code here: this is a media test harness, not
//! a sender, and it listens on loopback only. Do not give it a wider address.
//!
//! ```sh
//! cargo run -p openplay-pipeline --example offer_to_android -- 127.0.0.1:47999 30 [--no-audio]
//! # Android emulator on the same machine: it reaches the host's loopback at 10.0.2.2
//! ```
//!
//! It prints one `A0 ...` line per measurement and exits after the given number
//! of seconds of media (or on failure, with a non-zero status).

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use openplay_pipeline::{
    create_data_channel, data_channels_available, CaptureConfig, EncoderType, Role, SdpKind,
    SenderPipeline, WebRtcEvent, WebRtcPeer, BASE_CHANNEL_LABEL,
};
use openplay_protocol::SignalingMessage;
use tokio::sync::mpsc;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
const KBPS: u32 = 4000;

fn main() {
    if let Err(e) = run() {
        eprintln!("A0 result=failed reason={e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let addr: SocketAddr = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:47999".to_string())
        .parse()
        .map_err(|e| format!("bad address: {e}"))?;
    if !addr.ip().is_loopback() {
        return Err("listen on a loopback address only".to_string());
    }
    let seconds: u64 = args
        .next()
        .map(|s| s.parse().map_err(|e| format!("bad seconds: {e}")))
        .transpose()?
        .unwrap_or(30);
    let audio = !args.any(|a| a == "--no-audio");

    gst::init().map_err(|e| format!("GStreamer init: {e}"))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("runtime: {e}"))?;
    let _guard = runtime.enter();

    let listener = TcpListener::bind(addr).map_err(|e| format!("bind {addr}: {e}"))?;
    println!("A0 listening={addr} audio={audio} seconds={seconds}");
    let (stream, peer_addr) = listener.accept().map_err(|e| format!("accept: {e}"))?;
    println!("A0 peer_connected={peer_addr}");
    stream
        .set_read_timeout(Some(Duration::from_millis(50)))
        .map_err(|e| format!("socket: {e}"))?;
    let mut writer = stream.try_clone().map_err(|e| format!("socket: {e}"))?;
    let mut reader = BufReader::new(stream);

    // A fixed size, as a screen gives: `videotestsrc` alone would be 320x240.
    let source = gst::parse::bin_from_description(
        &format!(
            "videotestsrc is-live=true pattern=ball ! capsfilter caps=\"video/x-raw,width={WIDTH},height={HEIGHT},framerate={FPS}/1\""
        ),
        true,
    )
    .map_err(|e| format!("videotestsrc: {e}"))?
    .upcast::<gst::Element>();
    #[cfg(target_os = "linux")]
    let capture = CaptureConfig::new(0, 0, WIDTH, HEIGHT, FPS);
    #[cfg(not(target_os = "linux"))]
    let capture = CaptureConfig::new(WIDTH, HEIGHT, FPS);
    let sender = SenderPipeline::with_source(source, &capture, EncoderType::X264, KBPS)
        .map_err(|e| format!("sender pipeline: {e}"))?;
    if audio {
        let tone = gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            .property("volume", 0.0f64)
            .build()
            .map_err(|e| format!("audiotestsrc: {e}"))?;
        sender
            .add_audio(tone)
            .map_err(|e| format!("audio branch: {e}"))?;
    }
    // As the sender does for a receiver that takes data channels.
    let mut data_channel = false;
    if data_channels_available() {
        sender
            .webrtcbin()
            .set_state(gst::State::Ready)
            .map_err(|e| format!("webrtcbin ready: {e}"))?;
        data_channel = create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).is_ok();
    }
    println!("A0 data_channel={data_channel}");

    let (events_tx, mut events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, events_tx);
    let started = Instant::now();
    sender.start().map_err(|e| format!("start: {e}"))?;

    let mut send = |message: &SignalingMessage| -> Result<(), String> {
        let line = serde_json::to_string(message).map_err(|e| format!("encode: {e}"))?;
        writer
            .write_all(line.as_bytes())
            .and_then(|()| writer.write_all(b"\n"))
            .map_err(|e| format!("send: {e}"))
    };

    let mut connected_at: Option<Instant> = None;
    let mut line = String::new();
    let mut remote_candidates = 0u32;
    loop {
        if let Some(at) = connected_at {
            if at.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
        } else if started.elapsed() > Duration::from_secs(60) {
            return Err("not connected after 60 s".to_string());
        }

        while let Ok(event) = events.try_recv() {
            match event {
                WebRtcEvent::LocalDescription { kind, sdp } => {
                    if kind != SdpKind::Offer {
                        return Err("the offerer made an answer".to_string());
                    }
                    println!(
                        "A0 offer_bytes={} offer_ms={}",
                        sdp.len(),
                        started.elapsed().as_millis()
                    );
                    for l in sdp.lines().filter(|l| {
                        l.starts_with("m=") || l.starts_with("a=rtpmap") || l.starts_with("a=fmtp")
                    }) {
                        println!("A0 offer_line {l}");
                    }
                    send(&SignalingMessage::SdpOffer { sdp })?;
                }
                WebRtcEvent::IceCandidate {
                    sdp_mline_index,
                    candidate,
                } => {
                    println!("A0 local_candidate {}", candidate_kind(&candidate));
                    let message = SignalingMessage::IceCandidate {
                        candidate,
                        sdp_mid: None,
                        sdp_mline_index: Some(sdp_mline_index),
                    };
                    // Sent as the sender sends it; noted when a receiver would drop it.
                    if let Err(e) = message.validate() {
                        println!("A0 local_candidate_fails_validate={e}");
                    }
                    send(&message)?;
                }
                WebRtcEvent::IceGatheringComplete => send(&SignalingMessage::IceComplete)?,
                WebRtcEvent::Connected => {
                    if connected_at.is_none() {
                        println!("A0 connected_ms={}", started.elapsed().as_millis());
                        connected_at = Some(Instant::now());
                        sender.request_keyframe();
                    }
                }
                WebRtcEvent::Disconnected => println!("A0 disconnected"),
                WebRtcEvent::Failed(reason) => return Err(format!("webrtc: {reason}")),
            }
        }

        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                if connected_at.is_none() {
                    return Err("the peer closed the connection".to_string());
                }
                println!("A0 peer_closed");
                break;
            }
            Ok(_) => {
                let message: SignalingMessage = serde_json::from_str(line.trim_end())
                    .map_err(|e| format!("the peer sent something that is not a message: {e}"))?;
                message
                    .validate()
                    .map_err(|e| format!("the peer's message fails validate(): {e}"))?;
                match message {
                    SignalingMessage::SdpAnswer { sdp } => {
                        println!(
                            "A0 answer_bytes={} answer_ms={} answer_has_h264={} answer_has_opus={} answer_nack={}",
                            sdp.len(),
                            started.elapsed().as_millis(),
                            sdp.to_ascii_lowercase().contains(" h264/90000"),
                            sdp.to_ascii_lowercase().contains(" opus/48000"),
                            openplay_pipeline::video_has_nack(&sdp),
                        );
                        for l in sdp.lines().filter(|l| {
                            l.starts_with("m=")
                                || l.starts_with("a=rtpmap")
                                || l.starts_with("a=fmtp")
                                || l.starts_with("a=setup")
                        }) {
                            println!("A0 answer_line {l}");
                        }
                        peer.set_remote_description(SdpKind::Answer, &sdp)
                            .map_err(|e| format!("answer refused: {e}"))?;
                        sender.receiver_repairs_losses(&sdp);
                    }
                    SignalingMessage::IceCandidate {
                        candidate,
                        sdp_mline_index,
                        ..
                    } => {
                        remote_candidates += 1;
                        println!("A0 remote_candidate {}", candidate_kind(&candidate));
                        // Same as the sender: a missing index means the first line.
                        peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                    }
                    SignalingMessage::IceComplete => {
                        println!("A0 remote_candidates={remote_candidates}");
                    }
                    other => println!("A0 ignored={}", kind_of(&other)),
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(format!("read: {e}")),
        }
    }

    println!("A0 remote_candidates={remote_candidates}");
    let counters = sender.counters();
    println!(
        "A0 result=ok media_seconds={} frames_sent={} video_bytes_sent={} audio_bytes_sent={}",
        connected_at.map_or(0, |at| at.elapsed().as_secs()),
        counters.frames(),
        counters.video_bytes(),
        counters.audio_bytes()
    );
    let _ = sender.stop();
    Ok(())
}

/// The message's kind only, never its content.
fn kind_of(message: &SignalingMessage) -> String {
    serde_json::to_value(message)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

/// A candidate's transport and type (`udp host`), or `empty`; never its address.
fn candidate_kind(candidate: &str) -> String {
    if candidate.is_empty() {
        return "empty".to_string();
    }
    let fields: Vec<&str> = candidate.split_whitespace().collect();
    let transport = fields.get(2).copied().unwrap_or("?").to_ascii_lowercase();
    let typ = fields
        .iter()
        .position(|f| *f == "typ")
        .and_then(|i| fields.get(i + 1))
        .copied()
        .unwrap_or("?");
    format!("{transport} {typ}")
}
