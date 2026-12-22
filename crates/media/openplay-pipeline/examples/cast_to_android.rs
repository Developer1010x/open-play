//! A whole OpenPlay cast to a receiver, over one signaling connection: TLS
//! pinned to the receiver's fingerprint, `SessionRequest`, the wait for Allow,
//! the typed code, `SessionAccept` believed only after the receiver's proof,
//! and then the sender's real WebRTC offer, trickle ICE both ways, pings, and
//! `session_end` at the end. Written for the Android app (#188): the receiver
//! is the app on an emulator or a phone, with its own TLS server and Allow gate.
//!
//! **A mirror of the sender, not the sender.** The handshake makes the calls of
//! `wait_for_session_accept` in `openplay-sender`'s `casting/openplay/handshake.rs`
//! in the same order (as `openplay-signaling`'s `pairing_probe` does, code path
//! only: it never claims to be remembered), and the media is the sender's own
//! `SenderPipeline` (same encoder chain, payloader caps, NACK and keyframe
//! settings) fed by `videotestsrc` instead of a screen, plus the "Share computer
//! sound" branch with a silent `audiotestsrc`, as `offer_to_android` does. What
//! differs: the code is read from stdin, there is no window, no reconnect and
//! no data channel (the Android receiver does not offer them yet).
//!
//! ```sh
//! cargo run -p openplay-pipeline --example cast_to_android -- \
//!     127.0.0.1:17290 AB:CD:...  30 [--no-audio] [--name "Cast probe"] [--pattern ball]
//! ```
//!
//! Prints one line per step (`CONNECTED`, `CODE_WANTED`, `CODE_SENT`,
//! `RECEIVER_PROVED_CODE`, `ACCEPTED`, `OFFER_SENT bytes=..`,
//! `ANSWER bytes=.. h264=.. opus=..`, `MEDIA_CONNECTED ms=..`, `PONG rtt_ms=..`,
//! `RESULT ok ...`); the code, SDP and candidates are never printed. Exit 0
//! after the given seconds of media; 2 if the connection is refused; 3 if the
//! receiver closes or says nothing for 120 s before media; 4 if the receiver
//! fails its proof or accepts without one; 5 on a `session_reject`; 1 on a
//! media failure.

use std::io::BufRead;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gstreamer as gst;
use openplay_crypto::client_config_pinned;
use openplay_crypto::pairing::{self, CodeExchange, Side};
use openplay_pipeline::{
    CaptureConfig, EncoderType, Role, SdpKind, SenderPipeline, WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{Capabilities, SessionEndReason, SignalingMessage};
use openplay_signaling::SignalingClient;
use tokio::sync::mpsc;
use url::Url;

const PROTOCOL_VERSION: u32 = 3;
const INSTALL_ID: &str = "cast-to-android-install";
const SILENCE_LIMIT: Duration = Duration::from_secs(120);
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
const KBPS: u32 = 4000;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: cast_to_android <host:port> <fingerprint> <seconds> \
                 [--no-audio] [--name <name>] [--pattern <videotestsrc pattern>]";
    let (address, fingerprint, seconds) = match args.as_slice() {
        [a, f, s, ..] => match s.parse::<u64>() {
            Ok(s) => (a.clone(), f.clone(), s),
            Err(_) => {
                eprintln!("{usage}");
                return ExitCode::from(64);
            }
        },
        _ => {
            eprintln!("{usage}");
            return ExitCode::from(64);
        }
    };
    let audio = !args.iter().any(|a| a == "--no-audio");
    let name = args
        .iter()
        .position(|a| a == "--name")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| "Cast probe".to_string());
    // `ball` by default, as A0: a picture the emulator's user-mode network can
    // carry without loss. `smpte` makes a busier picture and a higher bitrate.
    let pattern = args
        .iter()
        .position(|a| a == "--pattern")
        .and_then(|i| args.get(i + 1))
        .filter(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .cloned()
        .unwrap_or_else(|| "ball".to_string());

    let tls = match client_config_pinned(&fingerprint) {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("bad fingerprint: {e:#}");
            return ExitCode::from(64);
        }
    };
    let Ok(url) = Url::parse(&format!("wss://{address}/")) else {
        eprintln!("bad address");
        return ExitCode::from(64);
    };

    let (code_tx, mut codes) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if code_tx.send(line.trim().to_string()).is_err() {
                return;
            }
        }
    });

    let (outgoing, mut incoming) = match SignalingClient::new(url, tls).connect().await {
        Ok(channels) => channels,
        Err(e) => {
            println!("REFUSED {e:#}");
            return ExitCode::from(2);
        }
    };
    println!("CONNECTED");

    let request = SignalingMessage::SessionRequest {
        sender_id: pairing::sender_id_for(INSTALL_ID, &fingerprint),
        display_name: name,
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities {
            video_codecs: vec!["h264".to_string()],
            audio_codecs: if audio {
                vec!["opus".to_string()]
            } else {
                Vec::new()
            },
            max_resolution: None,
            max_framerate: Some(FPS),
            supports_cursor: true,
        },
        paired: false,
    };
    if outgoing.send(request).await.is_err() {
        println!("CLOSED before the request was sent");
        return ExitCode::from(3);
    }

    // ── The gate: Allow, the code, the receiver's proof ──
    let mut key: Option<pairing::SessionKey> = None;
    let mut proved = false;
    loop {
        let message = match tokio::time::timeout(SILENCE_LIMIT, incoming.recv()).await {
            Ok(Some(m)) => m,
            Ok(None) => {
                println!("CLOSED");
                return ExitCode::from(3);
            }
            Err(_) => {
                println!("NO_REPLY");
                return ExitCode::from(3);
            }
        };
        match message {
            SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                println!("CODE_WANTED");
                let Some(code) = codes.recv().await else {
                    println!("CLOSED no code was typed");
                    return ExitCode::from(3);
                };
                let (exchange, message) = CodeExchange::start(Side::Sender, &code, &fingerprint);
                let k = match exchange.finish(&receiver_pub_ecdh) {
                    Ok(k) => k,
                    Err(e) => {
                        println!("UNPROVEN the receiver's challenge is broken: {e}");
                        return ExitCode::from(4);
                    }
                };
                let answer = SignalingMessage::PairingResponse {
                    sender_pub_ecdh: message,
                    pin_proof: k.proof(Side::Sender),
                };
                if outgoing.send(answer).await.is_err() {
                    println!("CLOSED");
                    return ExitCode::from(3);
                }
                println!("CODE_SENT");
                key = Some(k);
            }
            SignalingMessage::PairingConfirm { confirm, .. } => {
                let Some(k) = &key else {
                    println!("UNPROVEN a confirm for a code never sent");
                    return ExitCode::from(4);
                };
                if !k.verify(Side::Receiver, &confirm) {
                    println!("UNPROVEN the receiver could not prove it knows the code");
                    return ExitCode::from(4);
                }
                println!("RECEIVER_PROVED_CODE");
                proved = true;
            }
            SignalingMessage::SessionAccept { .. } => {
                if !proved {
                    println!("UNPROVEN the receiver accepted without a proof");
                    return ExitCode::from(4);
                }
                println!("ACCEPTED");
                break;
            }
            SignalingMessage::SessionReject { reason } => {
                println!(
                    "REJECTED {}",
                    serde_json::to_string(&SignalingMessage::SessionReject { reason })
                        .expect("a message serialises")
                );
                return ExitCode::from(5);
            }
            SignalingMessage::AuthChallenge { .. } => {
                println!("UNPROVEN the receiver expects a pairing this probe never claimed");
                return ExitCode::from(4);
            }
            _ => {}
        }
    }

    // ── Media, only after the accept, as the sender does ──
    match cast(&outgoing, &mut incoming, seconds, audio, &pattern).await {
        Ok(()) => {
            let _ = outgoing
                .send(SignalingMessage::SessionEnd {
                    reason: SessionEndReason::UserStopped,
                })
                .await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("RESULT failed {e}");
            ExitCode::from(1)
        }
    }
}

async fn cast(
    outgoing: &mpsc::Sender<SignalingMessage>,
    incoming: &mut mpsc::Receiver<SignalingMessage>,
    seconds: u64,
    audio: bool,
    pattern: &str,
) -> Result<(), String> {
    use gstreamer::prelude::*;
    gst::init().map_err(|e| format!("GStreamer init: {e}"))?;
    let source = gst::parse::bin_from_description(
        &format!(
            "videotestsrc is-live=true pattern={pattern} ! timeoverlay font-desc=\"Sans 48\" ! capsfilter caps=\"video/x-raw,width={WIDTH},height={HEIGHT},framerate={FPS}/1\""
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

    let (events_tx, mut events) = mpsc::unbounded_channel::<WebRtcEvent>();
    let peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, events_tx);
    let started = Instant::now();
    sender.start().map_err(|e| format!("start: {e}"))?;

    let send = |m: SignalingMessage| {
        outgoing
            .try_send(m)
            .map_err(|e| format!("signaling send: {e}"))
    };
    let mut connected_at: Option<Instant> = None;
    let mut ping = tokio::time::interval(Duration::from_secs(5));
    let mut remote_candidates = 0u32;
    let mut pongs = 0u32;
    let result = loop {
        if let Some(at) = connected_at {
            if at.elapsed() >= Duration::from_secs(seconds) {
                break Ok(());
            }
        } else if started.elapsed() > Duration::from_secs(60) {
            break Err("not connected after 60 s".to_string());
        }
        tokio::select! {
            event = events.recv() => match event {
                Some(WebRtcEvent::LocalDescription { kind, sdp }) => {
                    if kind != SdpKind::Offer {
                        break Err("the offerer made an answer".to_string());
                    }
                    println!("OFFER_SENT bytes={} ms={}", sdp.len(), started.elapsed().as_millis());
                    send(SignalingMessage::SdpOffer { sdp })?;
                }
                Some(WebRtcEvent::IceCandidate { sdp_mline_index, candidate }) => {
                    let m = SignalingMessage::IceCandidate {
                        candidate,
                        sdp_mid: None,
                        sdp_mline_index: Some(sdp_mline_index),
                    };
                    send(m)?;
                }
                Some(WebRtcEvent::IceGatheringComplete) => send(SignalingMessage::IceComplete)?,
                Some(WebRtcEvent::Connected) => {
                    if connected_at.is_none() {
                        println!("MEDIA_CONNECTED ms={}", started.elapsed().as_millis());
                        connected_at = Some(Instant::now());
                        sender.request_keyframe();
                    }
                }
                Some(WebRtcEvent::Disconnected) => println!("MEDIA_DISCONNECTED"),
                Some(WebRtcEvent::Failed(reason)) => break Err(format!("webrtc: {reason}")),
                None => break Err("webrtc events closed".to_string()),
            },
            message = incoming.recv() => match message {
                Some(SignalingMessage::SdpAnswer { sdp }) => {
                    let lower = sdp.to_ascii_lowercase();
                    println!(
                        "ANSWER bytes={} ms={} h264={} opus={} nack={}",
                        sdp.len(),
                        started.elapsed().as_millis(),
                        lower.contains(" h264/90000"),
                        lower.contains(" opus/48000"),
                        openplay_pipeline::video_has_nack(&sdp),
                    );
                    peer.set_remote_description(SdpKind::Answer, &sdp)
                        .map_err(|e| format!("answer refused: {e}"))?;
                    sender.receiver_repairs_losses(&sdp);
                }
                Some(SignalingMessage::IceCandidate { candidate, sdp_mline_index, .. }) => {
                    remote_candidates += 1;
                    peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                }
                Some(SignalingMessage::Pong { timestamp_ms, .. }) => {
                    pongs += 1;
                    println!("PONG rtt_ms={}", now_millis().saturating_sub(timestamp_ms));
                }
                Some(SignalingMessage::SessionEnd { reason }) => {
                    break Err(format!("receiver sent session_end {reason:?}"));
                }
                Some(_) => {}
                None => break Err("the receiver closed signaling".to_string()),
            },
            _ = ping.tick() => {
                let _ = outgoing.try_send(SignalingMessage::Ping { timestamp_ms: now_millis() });
            }
        }
    };
    let counters = sender.counters();
    println!(
        "RESULT {} media_seconds={} frames_sent={} video_bytes_sent={} audio_bytes_sent={} remote_candidates={} pongs={}",
        if result.is_ok() { "ok" } else { "stopped" },
        connected_at.map_or(0, |at| at.elapsed().as_secs()),
        counters.frames(),
        counters.video_bytes(),
        counters.audio_bytes(),
        remote_candidates,
        pongs,
    );
    let _ = sender.stop();
    result
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
