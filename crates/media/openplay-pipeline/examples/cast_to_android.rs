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
//! differs: the code is read from stdin, there is no window and no reconnect.
//!
//! **Abilities (#195-#197).** With `--send-file`, `--clip` or `--link`, and a
//! receiver that says `data_channels: true`, the offer carries the base data
//! channel (as `open_base_data_channel` in the sender's `session.rs`), and once
//! media is up the probe asks for each ability in turn on signaling, waits for
//! the receiver's person to allow it, opens the ability's channel and runs the
//! real `openplay-abilities` code over it: `quick_send::Sender` for the file,
//! `ClipboardLink` for the text (then it waits for text sent back, and says only
//! whether it matches `--expect-clip`), and `validate_link` before the link is
//! sent on a `link` channel as one UTF-8 message. Pick Up has no transport in the
//! desktop apps yet; that framing is the Android app's (`LinksHub`).
//! `--hostile-link` first sends `javascript:alert(1)` unchecked, which the
//! receiver must refuse before any prompt.
//!
//! ```sh
//! cargo run -p openplay-pipeline --example cast_to_android -- \
//!     127.0.0.1:17290 AB:CD:...  30 [--no-audio] [--name "Cast probe"] [--pattern ball] \
//!     [--send-file <path>] [--clip <text>] [--expect-clip <text>] [--link <url>] [--hostile-link]
//! ```
//!
//! Prints one line per step (`CONNECTED`, `CODE_WANTED`, `CODE_SENT`,
//! `RECEIVER_PROVED_CODE`, `ACCEPTED`, `OFFER_SENT bytes=..`,
//! `ANSWER bytes=.. h264=.. opus=..`, `MEDIA_CONNECTED ms=..`, `PONG rtt_ms=..`,
//! `RESULT ok ...`; with abilities `ABILITY_GRANTED kind=..`, `FILE_ACCEPTED`,
//! `FILE_DONE bytes=..`, `CLIPBOARD_SENT bytes=..`, `CLIPBOARD_RECEIVED bytes=..
//! matches=..`, `LINK_SENT`, `LINKS_DONE`); the code, SDP, candidates and
//! clipboard text are never printed. Exit 0
//! after the given seconds of media; 2 if the connection is refused; 3 if the
//! receiver closes or says nothing for 120 s before media; 4 if the receiver
//! fails its proof or accepts without one; 5 on a `session_reject`; 1 on a
//! media failure.

use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gstreamer as gst;
use openplay_abilities::clipboard::{Arrived, ClipboardItem, ClipboardLink, ClipboardMode};
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{Flush, Outbox, SendPlan, Sender, SenderEvent};
use openplay_abilities::{validate_link, Abilities, Ability, Scope};
use openplay_crypto::client_config_pinned;
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, Side};
use openplay_pipeline::{
    accept_data_channels, create_data_channel, CaptureConfig, DataChannel, DataChannelEvent,
    DataChannelEvents, EncoderType, Role, SdpKind, SenderPipeline, WebRtcEvent, WebRtcPeer,
    BASE_CHANNEL_LABEL,
};
use openplay_protocol::{
    AbilityAction, AbilityMessage, Capabilities, SessionEndReason, SignalingMessage,
};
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
/// How long the abilities may take, the person's taps included.
const LINKS_LIMIT: Duration = Duration::from_secs(600);

/// What to do over data channels once media is up.
#[derive(Clone, Default)]
struct Links {
    file: Option<PathBuf>,
    clip: Option<String>,
    expect_clip: Option<String>,
    link: Option<String>,
    hostile_link: bool,
}

impl Links {
    fn any(&self) -> bool {
        self.file.is_some() || self.clip.is_some() || self.link.is_some()
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: cast_to_android <host:port> <fingerprint> <seconds> \
                 [--no-audio] [--name <name>] [--pattern <videotestsrc pattern>] \
                 [--send-file <path>] [--clip <text>] [--expect-clip <text>] [--link <url>] \
                 [--hostile-link]";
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
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let links = Links {
        file: flag("--send-file").map(PathBuf::from),
        clip: flag("--clip"),
        expect_clip: flag("--expect-clip"),
        link: flag("--link"),
        hostile_link: args.iter().any(|a| a == "--hostile-link"),
    };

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
        files_only: false,
    };
    if outgoing.send(request).await.is_err() {
        println!("CLOSED before the request was sent");
        return ExitCode::from(3);
    }

    // ── The gate: Allow, the code, the receiver's proof ──
    let mut key: Option<pairing::SessionKey> = None;
    let mut proved = false;
    let receiver_takes_data;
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
            SignalingMessage::SessionAccept { data_channels, .. } => {
                if !proved {
                    println!("UNPROVEN the receiver accepted without a proof");
                    return ExitCode::from(4);
                }
                println!("ACCEPTED data_channels={data_channels}");
                receiver_takes_data = data_channels;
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
    if links.any() && !receiver_takes_data {
        println!("RESULT failed the receiver carries no data channels");
        return ExitCode::from(1);
    }
    match cast(&outgoing, &mut incoming, seconds, audio, &pattern, links).await {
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
    links: Links,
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
    // The base channel, before the offer, as the sender's `open_base_data_channel`:
    // every channel the receiver opens is refused.
    let mut held_base = None;
    if links.any() {
        let (refused_tx, _refused) = mpsc::unbounded_channel();
        accept_data_channels(sender.webrtcbin(), |_label| false, refused_tx);
        sender
            .webrtcbin()
            .set_state(gst::State::Ready)
            .map_err(|e| format!("webrtcbin to READY: {e}"))?;
        held_base = Some(
            create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL)
                .map_err(|e| format!("base channel: {e}"))?,
        );
    }
    let started = Instant::now();
    sender.start().map_err(|e| format!("start: {e}"))?;
    let (ability_tx, ability_rx) = mpsc::unbounded_channel::<AbilityMessage>();
    let mut ability_rx = Some(ability_rx);
    let mut links_task: Option<tokio::task::JoinHandle<Result<(), String>>> = None;
    let mut links_done = !links.any();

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
        if let Some(task) = links_task.as_mut().filter(|t| t.is_finished()) {
            let outcome = task.await.map_err(|e| format!("links task: {e}"))?;
            links_task = None;
            links_done = true;
            match outcome {
                Ok(()) => println!("LINKS_DONE"),
                Err(e) => break Err(format!("links: {e}")),
            }
        }
        if let Some(at) = connected_at {
            if at.elapsed() >= Duration::from_secs(seconds) && links_done {
                break Ok(());
            }
            if at.elapsed() >= LINKS_LIMIT + Duration::from_secs(seconds) {
                break Err("the abilities did not finish in time".to_string());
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
                        if let (true, Some(rx)) = (links.any(), ability_rx.take()) {
                            links_task = Some(tokio::spawn(run_links(
                                links.clone(),
                                sender.webrtcbin().clone(),
                                outgoing.clone(),
                                rx,
                            )));
                        }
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
                Some(SignalingMessage::Ability(message)) => {
                    let _ = ability_tx.send(message);
                }
                Some(_) => {}
                None => break Err("the receiver closed signaling".to_string()),
            },
            _ = tokio::time::sleep(Duration::from_millis(200)), if links_task.is_some() => {}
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
    if let Some(task) = links_task {
        task.abort();
    }
    drop(held_base);
    let _ = sender.stop();
    result
}

/// Asks for `kind` on signaling and waits for the receiver's answer.
async fn ask(
    kind: &str,
    outgoing: &mpsc::Sender<SignalingMessage>,
    answers: &mut mpsc::UnboundedReceiver<AbilityMessage>,
) -> Result<(), String> {
    outgoing
        .send(SignalingMessage::Ability(AbilityMessage::new(
            kind,
            AbilityAction::Request,
        )))
        .await
        .map_err(|e| format!("signaling send: {e}"))?;
    println!("ABILITY_ASKED kind={kind}");
    loop {
        let answer = answers
            .recv()
            .await
            .ok_or("signaling closed while asking")?;
        if answer.kind != kind {
            continue;
        }
        match answer.action {
            AbilityAction::Grant => {
                println!("ABILITY_GRANTED kind={kind}");
                return Ok(());
            }
            AbilityAction::Deny { reason } => return Err(format!("{kind} denied: {reason:?}")),
            AbilityAction::Stop => return Err(format!("{kind} stopped by the receiver")),
            _ => {}
        }
    }
}

/// Opens the ability's channel and waits for it to open.
async fn open(
    webrtcbin: &gst::Element,
    kind: &str,
) -> Result<(DataChannel, DataChannelEvents), String> {
    let (channel, mut events) =
        create_data_channel(webrtcbin, kind).map_err(|e| format!("{kind} channel: {e}"))?;
    match tokio::time::timeout(Duration::from_secs(15), events.recv()).await {
        Ok(Some(DataChannelEvent::Open)) => Ok((channel, events)),
        other => Err(format!("{kind} channel did not open: {other:?}")),
    }
}

/// Grants as the sender keeps them: the receiver said yes to `ability`.
fn granted(ability: Ability) -> Abilities {
    let mut grants = Abilities::new(PairedStore::new(PathBuf::new()));
    if let Ok(prompt) = grants.request("receiver", "receiver", ability, Scope::Session) {
        let id = prompt.id();
        grants.decide(id, true);
    }
    grants
}

async fn run_links(
    links: Links,
    webrtcbin: gst::Element,
    outgoing: mpsc::Sender<SignalingMessage>,
    mut answers: mpsc::UnboundedReceiver<AbilityMessage>,
) -> Result<(), String> {
    let started = Instant::now();
    let now = || Millis(started.elapsed().as_millis() as u64);

    if let Some(path) = &links.file {
        ask("files", &outgoing, &mut answers).await?;
        let (channel, mut events) = open(&webrtcbin, "files").await?;
        let plan =
            SendPlan::from_paths(std::slice::from_ref(path)).map_err(|e| format!("plan: {e}"))?;
        let total = plan.total_bytes();
        let mut sender = Sender::new(plan);
        let mut outbox = Outbox::new();
        loop {
            match outbox.pump_sender(&mut sender, &channel) {
                Ok(Flush::Sent) | Ok(Flush::Busy) => {}
                Ok(Flush::Closed) => return Err("files channel closed".into()),
                Err(e) => return Err(format!("source: {e}")),
            }
            tokio::select! {
                event = events.recv() => match event {
                    Some(DataChannelEvent::Message(frame)) => match sender.on_frame(&frame) {
                        SenderEvent::Nothing => {}
                        SenderEvent::Accepted => println!("FILE_ACCEPTED"),
                        SenderEvent::Done => {
                            println!("FILE_DONE bytes={total}");
                            break;
                        }
                        other => return Err(format!("transfer ended: {other:?}")),
                    },
                    Some(DataChannelEvent::Closed) | None => return Err("files channel closed".into()),
                    Some(_) => {}
                },
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
        channel.close();
    }

    // Held open until the end, so the receiver's clipboard sharing stays up.
    let mut held_clipboard = None;
    if let Some(text) = &links.clip {
        ask("clipboard", &outgoing, &mut answers).await?;
        let (channel, mut events) = open(&webrtcbin, "clipboard").await?;
        let grants = granted(Ability::Clipboard);
        let mut link = ClipboardLink::new("receiver", ClipboardMode::OnDemand);
        let frames = link
            .send_now(&grants, &ClipboardItem::text(text), now())
            .map_err(|why| format!("clipboard refused here: {why:?}"))?;
        let mut outbox = Outbox::new();
        outbox.queue(frames);
        while outbox.flush(&channel) == Flush::Busy {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!("CLIPBOARD_SENT bytes={}", text.len());
        if let Some(expected) = &links.expect_clip {
            println!("CLIPBOARD_WAITING for text sent back");
            let back = tokio::time::timeout(Duration::from_secs(180), async {
                loop {
                    match events.recv().await {
                        Some(DataChannelEvent::Message(frame)) => {
                            match link.on_frame(&grants, &frame, now()) {
                                Arrived::Text(back) => return Ok(back),
                                Arrived::Nothing => {}
                                other => {
                                    return Err(format!("clipboard from the receiver: {other:?}"))
                                }
                            }
                        }
                        Some(DataChannelEvent::Closed) | None => {
                            return Err("clipboard channel closed".to_string())
                        }
                        Some(_) => {}
                    }
                }
            })
            .await;
            match back {
                Ok(Ok(back)) => println!(
                    "CLIPBOARD_RECEIVED bytes={} matches={}",
                    back.len(),
                    &back == expected
                ),
                Ok(Err(e)) => return Err(e),
                Err(_) => println!("CLIPBOARD_NOTHING_BACK in 180 s"),
            }
        }
        held_clipboard = Some(channel);
    }

    if let Some(raw) = &links.link {
        // The real check first: a sender never sends what it would refuse.
        let checked = validate_link(raw).map_err(|e| format!("link refused here: {e}"))?;
        ask("link", &outgoing, &mut answers).await?;
        let (channel, _events) = open(&webrtcbin, "link").await?;
        if links.hostile_link {
            channel
                .send(b"javascript:alert(1)")
                .map_err(|e| format!("link send: {e}"))?;
            println!("HOSTILE_LINK_SENT");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        channel
            .send(checked.url().as_str().as_bytes())
            .map_err(|e| format!("link send: {e}"))?;
        println!("LINK_SENT host_bytes={}", checked.display_host().len());
    }

    if links.link.is_some() {
        // Time for the person to press Open before the cast may end.
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
    drop(held_clipboard);
    Ok(())
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
