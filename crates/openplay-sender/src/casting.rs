use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use gstreamer_app as gst_app;
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use openplay_airplay::session::{AirPlaySession, SessionEvent as AirPlayEvent};
use openplay_capture::CaptureSession;
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, SessionKey, Side};
use openplay_miracast::session::{MiracastSession, SessionEvent as MiracastEvent};
use openplay_pipeline::{
    probe_best_encoder, system_audio_source, AirPlaySenderPipeline, CaptureConfig, Crop,
    EncoderType, MiracastSenderPipeline, Role, SdpKind, SenderPipeline, StreamCounters,
    WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{
    Capabilities, RejectReason, Resolution, SessionEndReason, SignalingMessage,
};
use openplay_signaling::SignalingClient;
use url::Url;

use crate::control::{CastControl, CastStats};

// ─── AirPlay ──────────────────────────────────────────────────────────────────

/// Config values needed for an AirPlay cast. The UI fills it from `AppConfig`,
/// so we need not add a new function parameter for every new config field.
#[derive(Debug, Clone)]
pub struct CastSettings {
    pub bitrate_kbps: u32,
    pub framerate: u32,
    pub force_sw_encode: bool,
    /// Name of this sender, shown on the receiver.
    pub display_name: String,
    /// Send the computer's sound also. Only for OpenPlay.
    pub share_audio: bool,
    /// Edges to cut from the picture. Only for OpenPlay.
    pub crop: Crop,
    /// A taller picture is scaled down to this. Only for OpenPlay.
    pub max_height: Option<u32>,
    /// Show a new extra screen on the receiver instead of a copy of this one.
    /// Only for OpenPlay.
    pub second_screen: bool,
}

/// Starts capturing the screen, or a new virtual monitor for a second screen.
async fn start_capture(
    second_screen: bool,
) -> Result<CaptureSession, openplay_capture::CaptureError> {
    if second_screen {
        CaptureSession::start_second_screen().await
    } else {
        CaptureSession::start().await
    }
}

pub async fn start_airplay_cast(
    receiver_addr: SocketAddr,
    settings: CastSettings,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    let CastSettings {
        bitrate_kbps,
        framerate,
        force_sw_encode,
        display_name,
        ..
    } = settings;

    status_callback("Starting screen capture...");

    let capture = match CaptureSession::start().await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };

    let capture_config = make_capture_config(&capture, framerate);
    let width = capture_config.width;
    let height = capture_config.height;

    info!(width, height, "Capture session started");
    status_callback("Connecting to AirPlay receiver...");

    let result = tokio_handle
        .spawn(async move {
            run_airplay_pipeline(
                receiver_addr,
                capture_config,
                bitrate_kbps,
                force_sw_encode,
                display_name,
                control,
            )
            .await
        })
        .await;

    match result {
        Ok(Ok(())) => status_callback("Casting ended"),
        Ok(Err(e)) => {
            let msg = e.to_string();
            if msg.contains("stopped by user") {
                status_callback("Casting stopped");
            } else {
                error!(%e, "AirPlay casting failed");
                status_callback(&format!("Casting failed: {e}"));
            }
        }
        Err(e) => {
            if e.is_cancelled() {
                status_callback("Casting stopped");
            } else {
                error!(%e, "AirPlay task panicked");
                status_callback(&format!("Casting error: {e}"));
            }
        }
    }
}

// ─── Miracast (Infrastructure / MICE) ─────────────────────────────────────────

/// `sink_addr` has the port with which the receiver was discovered or added.
/// Earlier this took only an `IpAddr` and put a hardcoded 7236, so the port of a
/// manually added sink was silently lost.
pub async fn start_miracast_cast(
    sink_addr: SocketAddr,
    bitrate_kbps: u32,
    framerate: u32,
    force_sw_encode: bool,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    status_callback("Starting screen capture...");

    let capture = match CaptureSession::start().await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };

    let capture_config = make_capture_config(&capture, framerate);

    status_callback("Connecting via Miracast...");

    let result = tokio_handle
        .spawn(async move {
            run_miracast_pipeline(
                sink_addr,
                capture_config,
                bitrate_kbps,
                force_sw_encode,
                control,
            )
            .await
        })
        .await;

    match result {
        Ok(Ok(())) => status_callback("Casting ended"),
        Ok(Err(e)) => {
            let msg = e.to_string();
            if msg.contains("stopped by user") {
                status_callback("Casting stopped");
            } else {
                error!(%e, "Miracast casting failed");
                status_callback(&format!("Casting failed: {e}"));
            }
        }
        Err(e) => {
            if e.is_cancelled() {
                status_callback("Casting stopped");
            } else {
                error!(%e, "Miracast task panicked");
                status_callback(&format!("Casting error: {e}"));
            }
        }
    }
}

// ─── Miracast P2P (Wi-Fi Direct, Linux only) ──────────────────────────────────

#[cfg(target_os = "linux")]
pub async fn start_miracast_p2p_cast(
    peer_mac: &str,
    bitrate_kbps: u32,
    framerate: u32,
    force_sw_encode: bool,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    status_callback("Starting screen capture...");

    let capture = match CaptureSession::start().await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };

    let capture_config = make_capture_config(&capture, framerate);

    let mac = peer_mac.to_string();

    status_callback("Forming Wi-Fi Direct P2P group...");

    let result = tokio_handle
        .spawn(async move {
            run_miracast_p2p_pipeline(&mac, capture_config, bitrate_kbps, force_sw_encode, control)
                .await
        })
        .await;

    match result {
        Ok(Ok(())) => status_callback("Casting ended"),
        Ok(Err(e)) => {
            error!(%e, "P2P Miracast casting failed");
            status_callback(&format!("Casting failed: {e}"));
        }
        Err(e) => {
            error!(%e, "P2P Miracast task panicked");
            status_callback(&format!("Casting error: {e}"));
        }
    }
}

// ─── Internal pipeline runners ────────────────────────────────────────────────

/// Selects the H.264 encoder for a cast.
///
/// `force_sw_encode` comes directly from `config.toml`. It is for debugging
/// hardware encoder problems, so we do not probe the registry at all. Otherwise
/// we probe, and use x264 if no hardware encoder is found.
fn select_encoder(force_sw_encode: bool) -> EncoderType {
    if force_sw_encode {
        info!("force_sw_encode is set, skipping hardware encoder probe");
        return EncoderType::X264;
    }

    probe_best_encoder().unwrap_or_else(|_| {
        warn!("No HW encoder found, falling back to x264");
        EncoderType::X264
    })
}

async fn run_airplay_pipeline(
    receiver_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    display_name: String,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for AirPlay"
    );

    let pipeline = AirPlaySenderPipeline::new(&capture_config, encoder_type, bitrate_kbps)?;

    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(32);

    pipeline.appsink().set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |appsink| {
                let sample = appsink
                    .pull_sample()
                    .map_err(|_| gstreamer::FlowError::Eos)?;
                let buffer = sample.buffer().ok_or(gstreamer::FlowError::Error)?;
                let map = buffer
                    .map_readable()
                    .map_err(|_| gstreamer::FlowError::Error)?;
                let data = map.as_slice().to_vec();
                let _ = frame_tx.try_send(data);
                Ok(gstreamer::FlowSuccess::Ok)
            })
            .build(),
    );

    let (width, height, framerate) = (
        capture_config.width,
        capture_config.height,
        capture_config.framerate,
    );
    info!(%receiver_addr, width, height, "Starting AirPlay session");
    let mut session = AirPlaySession::start(receiver_addr, width, height, framerate, &display_name)
        .await
        .map_err(|e| anyhow::anyhow!("AirPlay session start failed: {e}"))?;

    match session.events().recv().await {
        Some(AirPlayEvent::Ready) => info!("AirPlay session ready"),
        Some(AirPlayEvent::Ended(Some(e))) => {
            return Err(anyhow::anyhow!("AirPlay setup failed: {e}"));
        }
        _ => return Err(anyhow::anyhow!("AirPlay session closed unexpectedly")),
    }

    pipeline.start()?;
    control.mark_streaming();
    info!("AirPlay pipeline started — streaming");

    let mut sent_codec_data = false;
    let mut frame_count: u64 = 0;

    while let Some(data) = frame_rx.recv().await {
        if control.is_stopped() {
            info!("AirPlay casting stopped by user");
            break;
        }
        if data.is_empty() {
            continue;
        }
        if !sent_codec_data {
            if let Some(sps_pps) = extract_sps_pps(&data) {
                if let Err(e) = session.send_codec_data(sps_pps).await {
                    error!(%e, "Failed to send codec data");
                    break;
                }
                sent_codec_data = true;
            }
        }
        if let Err(e) = session.send_video_frame(data).await {
            error!(%e, "Failed to send video frame");
            break;
        }
        frame_count += 1;
        if frame_count.is_multiple_of(300) {
            info!(frame_count, "AirPlay streaming...");
        }
    }

    info!(frame_count, "AirPlay casting ended");
    pipeline.stop()?;
    let _ = session.stop().await;
    Ok(())
}

async fn run_miracast_pipeline(
    sink_addr: SocketAddr,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for Miracast"
    );

    info!(%sink_addr, "Starting Miracast WFD negotiation");
    let mut session = MiracastSession::start(sink_addr)
        .await
        .map_err(|e| anyhow::anyhow!("Miracast session failed: {e}"))?;

    let (_width, _height, _fps, rtp_port, rtp_addr) = match session.events().recv().await {
        Some(MiracastEvent::Ready {
            width,
            height,
            fps,
            rtp_port,
            sink_addr,
        }) => {
            info!(
                width,
                height, fps, rtp_port, "Miracast negotiation complete"
            );
            (width, height, fps, rtp_port, sink_addr)
        }
        Some(MiracastEvent::Ended(Some(e))) => {
            return Err(anyhow::anyhow!("Miracast negotiation failed: {e}"));
        }
        _ => return Err(anyhow::anyhow!("Miracast session closed unexpectedly")),
    };

    let sink_ip = rtp_addr.ip().to_string();
    let pipeline = MiracastSenderPipeline::new(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
    )?;

    pipeline.start()?;
    control.mark_streaming();
    info!("Miracast pipeline started — streaming to {sink_ip}:{rtp_port}");

    loop {
        if control.is_stopped() {
            info!("Miracast casting stopped by user");
            break;
        }
        tokio::select! {
            event = session.events().recv() => {
                match event {
                    Some(MiracastEvent::Ended(err)) => {
                        if let Some(e) = err { warn!(%e, "Miracast ended with error"); }
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }

    pipeline.stop()?;
    info!("Miracast casting ended");
    Ok(())
}

#[cfg(target_os = "linux")]
async fn run_miracast_p2p_pipeline(
    peer_mac: &str,
    capture_config: CaptureConfig,
    bitrate_kbps: u32,
    force_sw_encode: bool,
    control: CastControl,
) -> anyhow::Result<()> {
    let encoder_type = select_encoder(force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for P2P Miracast"
    );

    let mut session = MiracastSession::start_wifi_direct(peer_mac, 7236)
        .await
        .map_err(|e| anyhow::anyhow!("P2P Miracast session failed: {e}"))?;

    let (_w, _h, _fps, rtp_port, rtp_addr) = match session.events().recv().await {
        Some(MiracastEvent::Ready {
            width,
            height,
            fps,
            rtp_port,
            sink_addr,
        }) => (width, height, fps, rtp_port, sink_addr),
        Some(MiracastEvent::Ended(Some(e))) => {
            return Err(anyhow::anyhow!("P2P negotiation failed: {e}"));
        }
        _ => return Err(anyhow::anyhow!("P2P Miracast closed unexpectedly")),
    };

    let sink_ip = rtp_addr.ip().to_string();
    let pipeline = MiracastSenderPipeline::new(
        &capture_config,
        encoder_type,
        bitrate_kbps,
        &sink_ip,
        rtp_port,
    )?;
    pipeline.start()?;
    control.mark_streaming();

    loop {
        if control.is_stopped() {
            break;
        }
        tokio::select! {
            event = session.events().recv() => {
                match event {
                    Some(MiracastEvent::Ended(_)) | None => break,
                    _ => {}
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }

    pipeline.stop()?;
    Ok(())
}

// ─── Capture config builder ────────────────────────────────────────────────────

fn make_capture_config(capture: &CaptureSession, framerate: u32) -> CaptureConfig {
    #[cfg(target_os = "linux")]
    {
        let node_id = capture.primary_source().map(|s| s.node_id).unwrap_or(0);
        let width = capture
            .primary_source()
            .and_then(|s| s.width)
            .unwrap_or(1920);
        let height = capture
            .primary_source()
            .and_then(|s| s.height)
            .unwrap_or(1080);
        CaptureConfig::new(capture.pipewire_fd(), node_id, width, height, framerate)
    }
    #[cfg(not(target_os = "linux"))]
    {
        CaptureConfig::new(capture.width(), capture.height(), framerate)
    }
}

// ─── H.264 NALU helpers ───────────────────────────────────────────────────────

fn extract_sps_pps(data: &[u8]) -> Option<Vec<u8>> {
    let mut sps: Option<&[u8]> = None;
    let mut pps: Option<&[u8]> = None;
    let nalu_positions = find_nalu_starts(data);

    for i in 0..nalu_positions.len() {
        let start = nalu_positions[i];
        let end = if i + 1 < nalu_positions.len() {
            nalu_positions[i + 1]
        } else {
            data.len()
        };
        let nalu = &data[start..end];
        let header_offset = if nalu.starts_with(&[0, 0, 0, 1]) {
            4
        } else if nalu.starts_with(&[0, 0, 1]) {
            3
        } else {
            continue;
        };
        if header_offset >= nalu.len() {
            continue;
        }
        match nalu[header_offset] & 0x1F {
            7 => sps = Some(nalu),
            8 => pps = Some(nalu),
            _ => {}
        }
    }

    match (sps, pps) {
        (Some(s), Some(p)) => {
            let mut result = Vec::with_capacity(s.len() + p.len());
            result.extend_from_slice(s);
            result.extend_from_slice(p);
            Some(result)
        }
        (Some(s), None) => Some(s.to_vec()),
        _ => None,
    }
}

fn find_nalu_starts(data: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push(i);
                i += 3;
                continue;
            } else if i + 3 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push(i);
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    starts
}

// ─── OpenPlay (WebRTC) ────────────────────────────────────────────────────────

/// Where to cast.
#[derive(Debug, Clone)]
pub struct OpenPlayTarget {
    /// All addresses advertised by the receiver, best one first.
    ///
    /// We keep all of them because mDNS gives every interface of the receiver. On a
    /// machine with Docker, the bridge addresses come before the real one. So we try
    /// one by one till one answers as the receiver.
    pub addrs: Vec<SocketAddr>,
    /// Certificate fingerprint from mDNS. The connection is pinned to it.
    ///
    /// It is `None` only for a receiver added by address. In that case we accept
    /// whatever certificate comes, and the approval code (tied to that certificate)
    /// proves who is on the other side.
    pub fingerprint: Option<String>,
}

/// File in the data directory listing receivers which need no code again.
const PAIRED_FILE: &str = "paired-receivers.json";

/// File which stores the id of this install.
const SENDER_ID_FILE: &str = "sender-id";

/// Status lines shown while an OpenPlay cast is running.
///
/// The UI takes any status having "ended", "failed", "stopped" or "error" as end
/// of cast. So these lines must not have those words.
const STATUS_CONNECTING: &str = "Connecting to OpenPlay receiver...";
const STATUS_AWAITING_CONSENT: &str = "Waiting for Allow to be pressed on the receiver...";
const STATUS_ENTER_CODE: &str = "Type the code shown on the receiver";
const STATUS_CHECKING_CODE: &str = "Checking the code...";
const STATUS_STREAMING: &str = "Casting";
const STATUS_RECONNECTING: &str = "Connection lost — reconnecting...";

/// Result of one session attempt, when it is not a final error.
#[derive(Debug)]
enum SessionOutcome {
    /// Receiver ended the cast on purpose.
    Ended,
    /// Could not reach the receiver, or it was busy. Media pipeline was not built,
    /// so the screen capture is still unused.
    NotStarted(String),
    /// Session was approved and then lost. The capture is already used up.
    Lost(String),
}

/// Wait time before the next reconnect, after `failures` failures in a row.
///
/// Retries are unlimited because a cast lasts till somebody ends it. Only Stop,
/// a refusal, or the receiver ending the cast will stop the retries.
fn reconnect_delay(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((1u64 << failures.min(4)).min(10))
}

/// Sleeps for `delay`. Returns `false` immediately if Stop is pressed.
async fn sleep_unless_stopped(delay: std::time::Duration, control: &CastControl) -> bool {
    let deadline = tokio::time::Instant::now() + delay;
    while tokio::time::Instant::now() < deadline {
        if control.is_stopped() {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    !control.is_stopped()
}

/// Casts to an OpenPlay receiver over WebRTC and reconnects if the link drops.
///
/// A reconnect is a new session request, so Allow has to be pressed again on the
/// receiver. This is intentional. A remembered device skips only the code, never
/// the prompt.
pub async fn start_openplay_cast(
    target: OpenPlayTarget,
    settings: CastSettings,
    tokio_handle: TokioHandle,
    control: CastControl,
    status_callback: impl Fn(&str) + 'static,
) {
    status_callback("Starting screen capture...");

    let mut capture = match start_capture(settings.second_screen).await {
        Ok(c) => c,
        Err(e) => {
            error!(%e, "Screen capture failed");
            status_callback(&format!("Capture failed: {e}"));
            return;
        }
    };
    status_callback(STATUS_CONNECTING);

    let mut reconnecting = false;
    let mut failures: u32 = 0;

    let result: anyhow::Result<()> = loop {
        let mut capture_config = make_capture_config(&capture, settings.framerate);
        capture_config.crop = settings.crop;
        capture_config.max_height = settings.max_height;
        info!(
            width = capture_config.width,
            height = capture_config.height,
            "Capture session started"
        );

        // `status_callback` is not `Send`, so the task sends status through this.
        let (status_tx, mut status_rx) = mpsc::unbounded_channel::<&'static str>();
        let task = tokio_handle.spawn(run_openplay_pipeline(
            target.clone(),
            capture_config,
            settings.clone(),
            control.clone(),
            status_tx,
        ));
        // The loop ends when the task finishes and drops its sender.
        while let Some(status) = status_rx.recv().await {
            status_callback(status);
        }

        let capture_used = match task.await {
            Ok(Ok(SessionOutcome::Ended)) => break Ok(()),
            Ok(Ok(SessionOutcome::NotStarted(reason))) if !reconnecting => {
                break Err(anyhow::anyhow!(reason))
            }
            Ok(Ok(SessionOutcome::NotStarted(reason))) => {
                failures = failures.saturating_add(1);
                info!(%reason, failures, "Reconnect did not succeed");
                false
            }
            Ok(Ok(SessionOutcome::Lost(reason))) => {
                warn!(%reason, "OpenPlay session lost");
                reconnecting = true;
                failures = 0;
                true
            }
            Ok(Err(e)) => break Err(e),
            Err(e) if e.is_cancelled() => break Err(anyhow::anyhow!("Casting stopped by user")),
            Err(e) => break Err(anyhow::anyhow!("internal error: {e}")),
        };

        status_callback(STATUS_RECONNECTING);
        if !sleep_unless_stopped(reconnect_delay(failures), &control).await {
            break Err(anyhow::anyhow!("Casting stopped by user"));
        }

        // One PipeWire connection of the portal serves only one pipeline, so take
        // a new one if it was used. The portal remembers the chosen screen, so
        // normally it does not ask again.
        if capture_used {
            capture = match start_capture(settings.second_screen).await {
                Ok(c) => c,
                Err(e) => break Err(anyhow::anyhow!("Screen capture: {e}")),
            };
        }
    };

    // Every branch must end with a message having "ended", "failed", "stopped" or
    // "error". The UI uses that to know the cast is over. Without it the Stop
    // button never goes away.
    match result {
        Ok(()) => status_callback("Casting ended"),
        Err(e) if e.to_string().contains("stopped by user") => status_callback("Casting stopped"),
        Err(e) => {
            error!(%e, "OpenPlay casting failed");
            status_callback(&format!("Casting failed: {e}"));
        }
    }
}

/// Open signaling channel to a receiver.
struct Connection {
    outgoing: mpsc::Sender<SignalingMessage>,
    incoming: mpsc::Receiver<SignalingMessage>,
    /// Fingerprint of the certificate presented on this connection.
    fingerprint: String,
}

/// Connects to the first advertised address which proves it is the receiver.
///
/// mDNS reports all addresses of a receiver. A machine with Docker advertises
/// `172.17.0.1` and `172.18.0.1` also, along with the address which other hosts
/// can actually reach. Those two come first, because `sort_by_connectability`
/// ranks all routable IPv4 equally and breaks the tie on numeric value. If we
/// dial only the first address, we reach our *own* Docker bridge and report the
/// receiver as unreachable.
///
/// Trying each address is safe because `tls_config` pins the receiver's
/// certificate fingerprint. Anything else answering on port 7290 fails the
/// handshake and is not mistaken for the receiver. A receiver added by address
/// has no fingerprint to pin, and there the approval code does the checking.
///
/// Each address needs its own timeout. An unreachable bridge address does not
/// refuse the connection, it just drops the packets. With the default TCP
/// timeout the user would watch a spinner for minutes.
async fn connect_to_receiver(target: &OpenPlayTarget) -> anyhow::Result<Connection> {
    const PER_ADDRESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    if target.addrs.is_empty() {
        anyhow::bail!("Receiver has no reachable address");
    }

    let mut last_error = None;
    for addr in &target.addrs {
        let url = match Url::parse(&format!("wss://{addr}")) {
            Ok(u) => u,
            Err(e) => {
                warn!(%addr, %e, "Skipping unusable receiver address");
                last_error = Some(format!("{addr}: {e}"));
                continue;
            }
        };

        // When there is nothing to pin, `seen` records which certificate came.
        let (tls_config, seen) = match &target.fingerprint {
            Some(fingerprint) => (
                openplay_crypto::client_config_pinned(fingerprint)
                    .map_err(|e| anyhow::anyhow!("Receiver certificate is not usable: {e}"))?,
                None,
            ),
            None => {
                let (config, seen) = openplay_crypto::client_config_unpinned()?;
                (config, Some(seen))
            }
        };

        let attempt = SignalingClient::new(url, tls_config).connect();
        match tokio::time::timeout(PER_ADDRESS_TIMEOUT, attempt).await {
            Ok(Ok((outgoing, incoming))) => {
                info!(%addr, "Connected to receiver");
                let fingerprint = match &seen {
                    Some(seen) => seen.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    None => target.fingerprint.clone(),
                };
                return Ok(Connection {
                    outgoing,
                    incoming,
                    fingerprint: fingerprint.context("The receiver showed no certificate")?,
                });
            }
            Ok(Err(e)) => {
                info!(%addr, %e, "Receiver did not answer on this address");
                last_error = Some(format!("{addr}: {e}"));
            }
            Err(_) => {
                info!(%addr, "Timed out on this address");
                last_error = Some(format!("{addr}: timed out"));
            }
        }
    }

    Err(anyhow::anyhow!(
        "Could not reach the receiver on any advertised address ({})",
        last_error.unwrap_or_else(|| "no addresses tried".to_string())
    ))
}

async fn run_openplay_pipeline(
    target: OpenPlayTarget,
    capture_config: CaptureConfig,
    settings: CastSettings,
    control: CastControl,
    status: mpsc::UnboundedSender<&'static str>,
) -> anyhow::Result<SessionOutcome> {
    let encoder_type = select_encoder(settings.force_sw_encode);
    info!(
        encoder = encoder_type.factory_name(),
        "Using encoder for OpenPlay"
    );

    let mut connection = match connect_to_receiver(&target).await {
        Ok(connection) => connection,
        Err(e) => return Ok(SessionOutcome::NotStarted(e.to_string())),
    };

    let data_dir = openplay_common::data_dir();
    let store = PairedStore::new(data_dir.join(PAIRED_FILE));
    let secret = store.secret(&connection.fingerprint);

    // Request a session and wait to be let in. Someone has to press a button on
    // the other side, so no timeout here.
    let request_sent = connection
        .outgoing
        .send(SignalingMessage::SessionRequest {
            sender_id: sender_id(data_dir.join(SENDER_ID_FILE)),
            display_name: sanitise_display_name(&settings.display_name),
            protocol_version: openplay_common::PROTOCOL_VERSION,
            capabilities: Capabilities {
                video_codecs: vec!["h264".to_string()],
                audio_codecs: settings
                    .share_audio
                    .then(|| "opus".to_string())
                    .into_iter()
                    .collect(),
                max_resolution: Some(Resolution {
                    width: capture_config.width,
                    height: capture_config.height,
                }),
                max_framerate: Some(capture_config.framerate),
                supports_cursor: true,
            },
            paired: secret.is_some(),
        })
        .await;
    if request_sent.is_err() {
        return Ok(SessionOutcome::NotStarted(
            "Signaling closed before the session request was sent".to_string(),
        ));
    }

    let _ = status.send(STATUS_AWAITING_CONSENT);
    let handshake = Handshake {
        fingerprint: &connection.fingerprint,
        secret,
        store: &store,
        control: &control,
        status: &status,
    };
    let admission =
        wait_for_session_accept(&connection.outgoing, &mut connection.incoming, handshake).await;
    control.clear_code();
    if let Admission::NotNow(reason) = admission? {
        return Ok(SessionOutcome::NotStarted(reason));
    }

    // Use the GPU only now, after we are let in.
    let pipeline = SenderPipeline::new(&capture_config, encoder_type, settings.bitrate_kbps)?;
    if settings.share_audio {
        pipeline.add_audio(system_audio_source()?)?;
    }
    if let Err(e) = pipeline.setup_bus_watch(openplay_pipeline::log_bus_message) {
        warn!(%e, "Could not watch the sender pipeline bus");
    }

    let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel::<WebRtcEvent>();
    let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, webrtc_tx);

    // Playing the pipeline makes webrtcbin ask for negotiation, which gives the offer.
    pipeline.start()?;
    info!("OpenPlay pipeline started — negotiating");

    let mut meter = StatsMeter::new(pipeline.counters(), encoder_type.label());
    let outcome = drive_session(
        &peer,
        &connection.outgoing,
        &mut connection.incoming,
        &mut webrtc_rx,
        &mut meter,
        &control,
        &status,
    )
    .await;
    control.set_stats(None);

    let reason = match &outcome {
        Ok(SessionOutcome::Lost(_)) => SessionEndReason::NetworkLost,
        _ => SessionEndReason::UserStopped,
    };
    let _ = connection
        .outgoing
        .send(SignalingMessage::SessionEnd { reason })
        .await;
    pipeline.stop()?;

    outcome
}

/// Receiver's reply to a session request, when it is not a refusal.
#[derive(Debug)]
enum Admission {
    Accepted,
    /// Not let in for a temporary reason: receiver is busy (it is busy for a short
    /// while with the session we just lost) or the link dropped.
    NotNow(String),
}

/// Things needed to prove ourselves and to check the receiver also.
struct Handshake<'a> {
    fingerprint: &'a str,
    /// Secret remembered from an earlier cast to this receiver.
    secret: Option<String>,
    store: &'a PairedStore,
    control: &'a CastControl,
    status: &'a mpsc::UnboundedSender<&'static str>,
}

/// Progress of the handshake.
enum Proof {
    NotAsked,
    CodeWanted {
        challenge: String,
    },
    CodeSent {
        key: SessionKey,
    },
    SecretSent {
        receiver_nonce: String,
        nonce: String,
    },
    /// Receiver has proved itself. Accept is believed only after this.
    Verified,
}

/// Runs the approval till the receiver accepts or the user gives up.
///
/// A "no" from the person at the receiver, or a wrong code, is an error and not
/// [`Admission::NotNow`]. So a reconnect never asks again after that.
///
/// A `SessionAccept` from a receiver which has not proved the code is refused.
/// Otherwise a fake receiver could just accept and get the screen.
async fn wait_for_session_accept(
    outgoing: &mpsc::Sender<SignalingMessage>,
    incoming: &mut mpsc::Receiver<SignalingMessage>,
    handshake: Handshake<'_>,
) -> anyhow::Result<Admission> {
    let Handshake {
        fingerprint,
        secret,
        store,
        control,
        status,
    } = handshake;
    let mut proof = Proof::NotAsked;
    let closed = || {
        Ok(Admission::NotNow(
            "Receiver closed the connection".to_string(),
        ))
    };

    loop {
        if control.is_stopped() {
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }

        if let Proof::CodeWanted { challenge } = &proof {
            if let Some(code) = control.take_code() {
                let (exchange, message) = CodeExchange::start(Side::Sender, &code, fingerprint);
                let key = exchange.finish(challenge)?;
                let answer = SignalingMessage::PairingResponse {
                    sender_pub_ecdh: message,
                    pin_proof: key.proof(Side::Sender),
                };
                if outgoing.send(answer).await.is_err() {
                    return closed();
                }
                let _ = status.send(STATUS_CHECKING_CODE);
                proof = Proof::CodeSent { key };
            }
        }

        let message = tokio::select! {
            message = incoming.recv() => match message {
                Some(message) => message,
                None => return closed(),
            },
            // Receiver is silent while its prompt is up, so Stop and the typed code
            // have to be checked on a timer also.
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => continue,
        };

        match message {
            SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                control.request_code();
                let _ = status.send(STATUS_ENTER_CODE);
                proof = Proof::CodeWanted {
                    challenge: receiver_pub_ecdh,
                };
            }
            SignalingMessage::PairingConfirm { confirm, .. } => {
                let Proof::CodeSent { key } = &proof else {
                    anyhow::bail!("The receiver confirmed a code which was never sent");
                };
                if !key.verify(Side::Receiver, &confirm) {
                    anyhow::bail!("The receiver could not prove it knows the code");
                }
                if let Err(e) = store.remember(fingerprint, &key.remembered_secret()) {
                    warn!(%e, "Could not remember this receiver");
                }
                proof = Proof::Verified;
            }
            SignalingMessage::AuthChallenge { nonce } => {
                let Some(secret) = &secret else {
                    anyhow::bail!("The receiver expects a pairing which this device does not have");
                };
                let mine = pairing::random_hex();
                let answer = SignalingMessage::AuthResponse {
                    proof: pairing::auth_proof(secret, Side::Sender, &nonce, &mine, fingerprint),
                    nonce: mine.clone(),
                };
                if outgoing.send(answer).await.is_err() {
                    return closed();
                }
                proof = Proof::SecretSent {
                    receiver_nonce: nonce,
                    nonce: mine,
                };
            }
            SignalingMessage::AuthConfirm { proof: theirs } => {
                let (
                    Proof::SecretSent {
                        receiver_nonce,
                        nonce,
                    },
                    Some(secret),
                ) = (&proof, &secret)
                else {
                    anyhow::bail!("The receiver confirmed a pairing which was never offered");
                };
                if !pairing::verify_auth_proof(
                    secret,
                    Side::Receiver,
                    receiver_nonce,
                    nonce,
                    fingerprint,
                    &theirs,
                ) {
                    anyhow::bail!("This is not the receiver paired with earlier");
                }
                proof = Proof::Verified;
            }
            SignalingMessage::SessionAccept {
                receiver_id,
                negotiated,
            } => {
                if !matches!(proof, Proof::Verified) {
                    anyhow::bail!(
                        "The receiver accepted without checking the code, so not casting"
                    );
                }
                info!(%receiver_id, codec = %negotiated.video_codec, "Session accepted");
                return Ok(Admission::Accepted);
            }
            SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
            } => return Ok(Admission::NotNow(describe_rejection(&RejectReason::Busy))),
            SignalingMessage::SessionReject { reason } => {
                // The secret is useless now. Next cast will ask for a code.
                if reason == RejectReason::NotPaired {
                    if let Err(e) = store.forget(fingerprint) {
                        warn!(%e, "Could not forget the old pairing");
                    }
                }
                return Err(anyhow::anyhow!("{}", describe_rejection(&reason)));
            }
            other => {
                debug!(msg = ?std::mem::discriminant(&other), "Ignoring pre-session message");
            }
        }
    }
}

/// Converts a rejection into a message for the user.
fn describe_rejection(reason: &RejectReason) -> String {
    match reason {
        RejectReason::Busy => "Receiver is already showing another device".to_string(),
        RejectReason::VersionMismatch => {
            "Receiver runs a different OpenPlay version — update both ends".to_string()
        }
        RejectReason::NoCompatibleCodecs => "Receiver does not support H.264".to_string(),
        RejectReason::NotPaired => {
            "The old pairing did not match. Cast again and type the new code".to_string()
        }
        RejectReason::Denied => "The person at the receiver declined the cast".to_string(),
        RejectReason::WrongCode => "Wrong code. Cast again to get a new one".to_string(),
    }
}

/// Passes SDP and ICE both ways till the cast ends.
async fn drive_session(
    peer: &WebRtcPeer,
    outgoing: &mpsc::Sender<SignalingMessage>,
    incoming: &mut mpsc::Receiver<SignalingMessage>,
    webrtc_rx: &mut mpsc::UnboundedReceiver<WebRtcEvent>,
    meter: &mut StatsMeter,
    control: &CastControl,
    status: &mpsc::UnboundedSender<&'static str>,
) -> anyhow::Result<SessionOutcome> {
    let lost = |reason: &str| Ok(SessionOutcome::Lost(reason.to_string()));
    let mut every_second = tokio::time::interval(std::time::Duration::from_secs(1));
    every_second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if control.is_stopped() {
            info!("OpenPlay casting stopped by user");
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }

        tokio::select! {
            event = webrtc_rx.recv() => {
                let Some(event) = event else {
                    return Err(anyhow::anyhow!("WebRTC event channel closed"));
                };
                match event {
                    WebRtcEvent::LocalDescription { kind, sdp } => {
                        if kind != SdpKind::Offer {
                            warn!(?kind, "Sender produced a description that is not an offer");
                            continue;
                        }
                        if outgoing.send(SignalingMessage::SdpOffer { sdp }).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        let message = SignalingMessage::IceCandidate {
                            candidate,
                            sdp_mid: None,
                            sdp_mline_index: Some(sdp_mline_index),
                        };
                        if outgoing.send(message).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::IceGatheringComplete => {
                        if outgoing.send(SignalingMessage::IceComplete).await.is_err() {
                            return lost("Receiver closed the connection");
                        }
                    }
                    WebRtcEvent::Connected => {
                        info!("Media session connected — streaming");
                        control.mark_streaming();
                        let _ = status.send(STATUS_STREAMING);
                    }
                    WebRtcEvent::Disconnected => return lost("Media session disconnected"),
                    WebRtcEvent::Failed(reason) => {
                        return lost(&reason);
                    }
                }
            }

            message = incoming.recv() => match message {
                Some(SignalingMessage::SdpAnswer { sdp }) => {
                    peer.set_remote_description(SdpKind::Answer, &sdp)
                        .map_err(|e| anyhow::anyhow!("Receiver sent an unusable answer: {e}"))?;
                }
                Some(SignalingMessage::IceCandidate { candidate, sdp_mline_index, .. }) => {
                    peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                }
                Some(SignalingMessage::IceComplete) => {
                    debug!("Receiver finished gathering ICE candidates");
                }
                Some(SignalingMessage::Pong { timestamp_ms, .. }) => {
                    meter.round_trip_ms = Some(now_millis().saturating_sub(timestamp_ms));
                }
                Some(SignalingMessage::SessionEnd { reason }) => {
                    info!(?reason, "Receiver ended the session");
                    return match reason {
                        SessionEndReason::NetworkLost | SessionEndReason::Timeout => {
                            lost("Receiver lost the connection")
                        }
                        SessionEndReason::UserStopped | SessionEndReason::Error => {
                            Ok(SessionOutcome::Ended)
                        }
                    };
                }
                Some(other) => {
                    debug!(msg = ?std::mem::discriminant(&other), "Unhandled signaling message");
                }
                None => return lost("Receiver closed the connection"),
            },

            _ = every_second.tick() => {
                control.set_stats(Some(meter.sample()));
                // No problem if a ping is lost, the next one goes after one second.
                let _ = outgoing.try_send(SignalingMessage::Ping {
                    timestamp_ms: now_millis(),
                });
            }

            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
        }
    }
}

/// Makes the configured name safe for a `SessionRequest`.
///
/// The receiver rejects the whole request if the name is empty, too long or has
/// control characters. So we clean it here. A wrongly configured name then gets
/// slightly shortened, instead of the cast failing without any explanation.
fn sanitise_display_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(openplay_protocol::MAX_NAME_CHARS)
        .collect();

    if cleaned.trim().is_empty() {
        "OpenPlay Sender".to_string()
    } else {
        cleaned
    }
}

/// Random id of this install, created on first use. The receiver stores the
/// remembered secret against it.
fn sender_id(path: PathBuf) -> String {
    if let Ok(saved) = std::fs::read_to_string(&path) {
        let saved = saved.trim();
        if !saved.is_empty() {
            return saved.to_string();
        }
    }

    let id = format!("openplay-{}", &pairing::random_hex()[..32]);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, &id));
    if let Err(e) = written {
        warn!(%e, "Could not save the sender id, pairing will not be remembered");
    }
    id
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Converts the pipeline's running totals into per-second values.
struct StatsMeter {
    counters: Arc<StreamCounters>,
    encoder: &'static str,
    last: (std::time::Instant, u64, u64, u64),
    round_trip_ms: Option<u64>,
}

impl StatsMeter {
    fn new(counters: Arc<StreamCounters>, encoder: &'static str) -> Self {
        Self {
            last: (std::time::Instant::now(), 0, 0, 0),
            counters,
            encoder,
            round_trip_ms: None,
        }
    }

    fn sample(&mut self) -> CastStats {
        let now = (
            std::time::Instant::now(),
            self.counters.frames(),
            self.counters.video_bytes(),
            self.counters.audio_bytes(),
        );
        let seconds = now.0.duration_since(self.last.0).as_secs_f32().max(0.001);
        let per_second = |new: u64, old: u64| new.saturating_sub(old) as f32 / seconds;
        let stats = CastStats {
            encoder: self.encoder,
            fps: per_second(now.1, self.last.1),
            video_kbps: per_second(now.2, self.last.2) * 8.0 / 1000.0,
            audio_kbps: per_second(now.3, self.last.3) * 8.0 / 1000.0,
            round_trip_ms: self.round_trip_ms,
        };
        self.last = now;
        stats
    }
}

#[cfg(test)]
mod openplay_tests {
    use super::*;

    #[test]
    fn a_configured_name_is_passed_through_unchanged() {
        assert_eq!(
            sanitise_display_name("Sandeepa's Laptop"),
            "Sandeepa's Laptop"
        );
    }

    #[test]
    fn an_empty_or_blank_name_falls_back_rather_than_being_rejected() {
        assert_eq!(sanitise_display_name(""), "OpenPlay Sender");
        assert_eq!(sanitise_display_name("   "), "OpenPlay Sender");
    }

    #[test]
    fn control_characters_are_stripped_so_the_receiver_does_not_reject_us() {
        assert_eq!(
            sanitise_display_name("Laptop\nWARN forged"),
            "LaptopWARN forged"
        );
    }

    #[test]
    fn an_over_long_name_is_trimmed_to_the_protocol_bound() {
        let long = "n".repeat(openplay_protocol::MAX_NAME_CHARS + 50);
        let out = sanitise_display_name(&long);
        assert_eq!(out.chars().count(), openplay_protocol::MAX_NAME_CHARS);
    }

    #[test]
    fn the_sender_id_is_stable_and_differs_per_install() {
        let dir = tempfile::tempdir().unwrap();
        let first = sender_id(dir.path().join("a"));
        assert_eq!(first, sender_id(dir.path().join("a")));
        assert_ne!(first, sender_id(dir.path().join("b")));
        assert!(first.starts_with("openplay-"));
    }
    use openplay_crypto::CertificateManager;
    use openplay_signaling::{IncomingMessage, SignalingServer};

    /// The sender must reach the receiver even when the first advertised address
    /// is dead. This is the normal case, not a corner case.
    ///
    /// mDNS advertises every interface. With Docker that includes `172.17.0.1` and
    /// `172.18.0.1` along with the real address, and `sort_by_connectability` puts
    /// them first (all three are routable IPv4, so the tie is broken on numeric
    /// value). A sender dialling only `addresses.first()` reached its *own* Docker
    /// bridge and reported the receiver as unreachable. This matches the fact that
    /// OpenPlay was never reported working between two machines.
    ///
    /// Here the dead first address is a closed loopback port, which refuses at once.
    /// A real bridge address drops packets instead, which the per-address timeout
    /// handles. In both cases the second address must win.
    #[tokio::test]
    async fn a_dead_first_address_does_not_stop_the_connection() {
        let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
        let certs =
            CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");
        let fingerprint = certs.fingerprint().to_string();

        let server = SignalingServer::bind(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            certs.server_config().expect("build a ServerConfig"),
        )
        .await
        .expect("bind an ephemeral loopback port");
        let live = server.local_addr().expect("read back the bound port");

        let (inbox_tx, _inbox) = mpsc::channel::<IncomingMessage>(8);
        let server_task = tokio::spawn(server.run(inbox_tx));

        // Nothing listens on loopback port 1, so the connection is refused. It does
        // not even reach the TLS pin check.
        let dead = SocketAddr::from(([127, 0, 0, 1], 1));
        let target = OpenPlayTarget {
            addrs: vec![dead, live],
            fingerprint: Some(fingerprint.clone()),
        };

        let connected = connect_to_receiver(&target)
            .await
            .expect("fall past the dead address and reach the live one");
        drop(connected);
        server_task.abort();
    }

    /// Gives `replies` to the handshake of a sender which has no secret.
    async fn admission_for(replies: Vec<SignalingMessage>) -> anyhow::Result<Admission> {
        let (tx, mut rx) = mpsc::channel(4);
        for reply in replies {
            tx.send(reply).await.expect("queue the reply");
        }
        drop(tx);
        let (outgoing, _sent) = mpsc::channel(4);
        let (status, _status_rx) = mpsc::unbounded_channel();
        let dir = tempfile::tempdir().unwrap();
        let handshake = Handshake {
            fingerprint: "aabb",
            secret: None,
            store: &PairedStore::new(dir.path().join("paired.json")),
            control: &CastControl::new(None),
            status: &status,
        };
        wait_for_session_accept(&outgoing, &mut rx, handshake).await
    }

    /// Reconnect must not become a way to keep troubling someone who said no.
    #[tokio::test]
    async fn a_denied_sender_is_not_allowed_to_retry() {
        for reason in [
            RejectReason::Denied,
            RejectReason::VersionMismatch,
            RejectReason::WrongCode,
        ] {
            let reply = SignalingMessage::SessionReject { reason };
            assert!(admission_for(vec![reply]).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_busy_receiver_or_dropped_link_may_be_retried() {
        let busy = SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
        };
        for replies in [vec![busy], vec![]] {
            assert!(matches!(
                admission_for(replies).await,
                Ok(Admission::NotNow(_))
            ));
        }
    }

    /// A fake receiver which skips the code must not get the screen.
    #[tokio::test]
    async fn an_accept_without_proof_is_refused() {
        let accept = SignalingMessage::SessionAccept {
            receiver_id: "impostor".to_string(),
            negotiated: openplay_protocol::NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: None,
                max_bitrate_kbps: 1000,
                framerate: 30,
            },
        };
        assert!(admission_for(vec![accept]).await.is_err());
    }

    fn accept() -> SignalingMessage {
        SignalingMessage::SessionAccept {
            receiver_id: "receiver".to_string(),
            negotiated: openplay_protocol::NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: None,
                max_bitrate_kbps: 1000,
                framerate: 30,
            },
        }
    }

    /// Full code flow with a receiver which knows the code. Then the next cast
    /// uses only what was remembered from the first.
    #[tokio::test]
    async fn a_typed_code_pairs_and_the_next_cast_needs_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = PairedStore::new(dir.path().join("paired.json"));
        let control = CastControl::new(None);
        let (outgoing, mut sent) = mpsc::channel(4);
        let (replies, mut incoming) = mpsc::channel(4);
        let (status, _status_rx) = mpsc::unbounded_channel();
        let handshake = |secret| Handshake {
            fingerprint: "aabb",
            secret,
            store: &store,
            control: &control,
            status: &status,
        };

        let receiver = async {
            let (exchange, message) = CodeExchange::start(Side::Receiver, "123456", "aabb");
            replies
                .send(SignalingMessage::PairingChallenge {
                    receiver_pub_ecdh: message,
                })
                .await
                .unwrap();
            while !control.wants_code() {
                tokio::task::yield_now().await;
            }
            control.submit_code("123456".to_string());

            let Some(SignalingMessage::PairingResponse {
                sender_pub_ecdh,
                pin_proof,
            }) = sent.recv().await
            else {
                panic!("expected the answer to the code");
            };
            let key = exchange.finish(&sender_pub_ecdh).unwrap();
            assert!(key.verify(Side::Sender, &pin_proof));
            replies
                .send(SignalingMessage::PairingConfirm {
                    confirm: key.proof(Side::Receiver),
                    receiver_cert_fingerprint: "aabb".to_string(),
                })
                .await
                .unwrap();
            replies.send(accept()).await.unwrap();
            key.remembered_secret()
        };
        let (admission, secret) = tokio::join!(
            wait_for_session_accept(&outgoing, &mut incoming, handshake(None)),
            receiver
        );
        assert!(matches!(admission, Ok(Admission::Accepted)));
        assert_eq!(store.secret("aabb").as_deref(), Some(secret.as_str()));

        let receiver = async {
            replies
                .send(SignalingMessage::AuthChallenge {
                    nonce: "theirs".to_string(),
                })
                .await
                .unwrap();
            let Some(SignalingMessage::AuthResponse { nonce, proof }) = sent.recv().await else {
                panic!("expected the proof of the secret");
            };
            assert!(pairing::verify_auth_proof(
                &secret,
                Side::Sender,
                "theirs",
                &nonce,
                "aabb",
                &proof
            ));
            let proof = pairing::auth_proof(&secret, Side::Receiver, "theirs", &nonce, "aabb");
            replies
                .send(SignalingMessage::AuthConfirm { proof })
                .await
                .unwrap();
            replies.send(accept()).await.unwrap();
        };
        let (admission, ()) = tokio::join!(
            wait_for_session_accept(&outgoing, &mut incoming, handshake(Some(secret.clone()))),
            receiver
        );
        assert!(matches!(admission, Ok(Admission::Accepted)));
        assert!(!control.wants_code());
    }

    #[test]
    fn reconnecting_backs_off_but_never_gives_up() {
        let delays = [0, 1, 2, 3, 4, 1000, u32::MAX].map(|n| reconnect_delay(n).as_secs());
        assert_eq!(delays, [1, 2, 4, 8, 10, 10, 10]);
    }

    #[tokio::test]
    async fn stop_interrupts_the_wait_before_a_reconnect() {
        let started = std::time::Instant::now();
        let long = std::time::Duration::from_secs(30);
        let control = CastControl::new(None);
        control.stop();
        assert!(!sleep_unless_stopped(long, &control).await);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// UI ends the cast on any status having one of these words.
    #[test]
    fn progress_messages_do_not_look_like_the_end_of_the_cast() {
        for status in [
            STATUS_CONNECTING,
            STATUS_AWAITING_CONSENT,
            STATUS_ENTER_CODE,
            STATUS_CHECKING_CODE,
            STATUS_STREAMING,
            STATUS_RECONNECTING,
        ] {
            for word in ["ended", "failed", "stopped", "error"] {
                assert!(!status.to_lowercase().contains(word), "{status:?}");
            }
        }
    }

    /// When no address is reachable, the error must say what was tried.
    ///
    /// Pinning makes it safe to try many addresses. So the user's error should still
    /// differentiate "nothing answered" from "something answered but it was not the
    /// receiver".
    #[tokio::test]
    async fn every_address_dead_reports_what_was_tried() {
        let certs =
            CertificateManager::load_or_generate(tempfile::tempdir().expect("temp dir").path())
                .expect("generate a certificate");
        let fingerprint = certs.fingerprint().to_string();

        let target = OpenPlayTarget {
            addrs: vec![SocketAddr::from(([127, 0, 0, 1], 1))],
            fingerprint: Some(fingerprint),
        };

        let err = connect_to_receiver(&target)
            .await
            .err()
            .expect("nothing is listening on port 1");
        let msg = err.to_string();
        assert!(
            msg.contains("127.0.0.1:1"),
            "the error should name the address that failed, got: {msg}"
        );
    }

    #[test]
    fn finds_both_kinds_of_nalu_start_codes() {
        let data = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce,
            0x38, 0x80,
        ];
        assert_eq!(find_nalu_starts(&data), vec![0, 8]);
    }
}
