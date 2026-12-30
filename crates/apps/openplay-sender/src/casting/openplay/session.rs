//! One approved session: the media pipeline and the WebRTC offer/ICE loop.

use super::*;

use super::clipboard::ClipboardSharer;
use super::connect::Connection;
use super::files::FileSender;
use super::handshake::{wait_for_session_accept, Admission, Handshake};
use super::identity::{sanitise_display_name, sender_id, PAIRED_FILE, SENDER_ID_FILE};
use super::reach::{no_way_found, DIRECT_LIMIT, NO_DIRECT};

pub(super) async fn run_openplay_pipeline(
    target: CastRoute,
    mut capture_config: CaptureConfig,
    settings: CastSettings,
    control: CastControl,
    status: mpsc::UnboundedSender<&'static str>,
) -> anyhow::Result<SessionOutcome> {
    // Each address may take 5 s to time out, so Stop has to be noticed while dialling.
    let mut connection = match unless_stopped(&control, target.connect()).await? {
        Ok(connection) => connection,
        Err(e) if target.is_reach() => return Ok(SessionOutcome::NotReached(e.to_string())),
        Err(e) => return Ok(SessionOutcome::NotStarted(e.to_string())),
    };

    let data_dir = openplay_common::data_dir();
    // Over a relay nothing is remembered and nothing remembered is used: the code
    // is asked for each time.
    let store = (!target.is_reach()).then(|| PairedStore::new(data_dir.join(PAIRED_FILE)));
    let secret = store
        .as_ref()
        .and_then(|store| store.secret(&connection.fingerprint));

    // Request a session and wait to be let in. Someone has to press a button on
    // the other side, so no timeout here.
    let request_sent = connection
        .outgoing
        .send(SignalingMessage::SessionRequest {
            // A different id for each receiver, so two receivers cannot link
            // this sender (see `pairing::sender_id_for`).
            sender_id: pairing::sender_id_for(
                &sender_id(data_dir.join(SENDER_ID_FILE)),
                &connection.fingerprint,
            ),
            display_name: sanitise_display_name(&settings.display_name),
            protocol_version: openplay_common::PROTOCOL_VERSION,
            capabilities: Capabilities {
                video_codecs: vec!["h264".to_string()],
                audio_codecs: settings
                    .share_audio
                    .then(|| "opus".to_string())
                    .into_iter()
                    .collect(),
                // A guessed size would be a false claim to the receiver.
                max_resolution: capture_config.size_known.then_some(Resolution {
                    width: capture_config.width,
                    height: capture_config.height,
                }),
                max_framerate: Some(capture_config.framerate),
                supports_cursor: true,
            },
            paired: secret.is_some(),
            files_only: false,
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
        store: store.as_ref(),
        control: &control,
        status: &status,
    };
    let admission =
        wait_for_session_accept(&connection.outgoing, &mut connection.incoming, handshake).await;
    control.clear_code();
    let (receiver_takes_data, screen) = match admission? {
        Admission::NotNow(reason) => return Ok(SessionOutcome::NotStarted(reason)),
        Admission::Accepted {
            data_channels,
            screen,
        } => (data_channels, screen),
    };
    // Start at what the receiver can use: a first burst above it is lost on Wi-Fi.
    let mut bitrate_kbps = settings.bitrate_kbps;
    if let Some((screen, most_kbps)) = screen {
        capture_config.fit_screen(screen, settings.second_screen);
        bitrate_kbps = bitrate_kbps.min(most_kbps.max(openplay_common::MIN_BITRATE_KBPS));
        info!(
            ?screen,
            bitrate_kbps,
            max_height = ?capture_config.max_height,
            preferred_size = ?capture_config.preferred_size,
            "Picture fitted to the receiver's screen"
        );
    }

    // Use the GPU only now, after we are let in. Sound Only never does.
    let pipeline = if settings.sound_only {
        Media::Sound(SoundSenderPipeline::new(system_audio_source()?)?)
    } else {
        let encoder_type = select_encoder(settings.force_sw_encode);
        info!(
            encoder = encoder_type.factory_name(),
            "Using encoder for OpenPlay"
        );
        let screen = SenderPipeline::new(&capture_config, encoder_type, bitrate_kbps)?;
        if settings.share_audio {
            screen.add_audio(system_audio_source()?)?;
        }
        Media::Screen(screen)
    };
    let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel::<WebRtcEvent>();
    // A pipeline error or end-of-stream (shared window closed, encoder died)
    // arrives as WebRtcEvent::Failed, so the cast ends and can reconnect.
    if let Err(e) = pipeline.setup_bus_watch(openplay_pipeline::bus_handler_with_events(
        webrtc_tx.clone(),
    )) {
        warn!(%e, "Could not watch the sender pipeline bus");
    }
    let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, webrtc_tx);
    if let Some(stun) = target.stun() {
        peer.set_stun_server(stun);
    }
    let can_carry_data = open_base_data_channel(pipeline.webrtcbin(), receiver_takes_data);
    let mut files = FileSender::new(can_carry_data, &control);
    let mut clipboard = ClipboardSharer::new(can_carry_data);

    // Playing the pipeline makes webrtcbin ask for negotiation, which gives the offer.
    pipeline.start()?;
    info!("OpenPlay pipeline started — negotiating");

    let mut meter = StatsMeter::new(pipeline.counters(), pipeline.label());
    let outcome = drive_session(
        &pipeline,
        &peer,
        bitrate_kbps,
        &mut connection,
        &mut webrtc_rx,
        &mut meter,
        &mut files,
        &mut clipboard,
        &control,
        &status,
        target
            .is_reach()
            .then(|| std::time::Instant::now() + DIRECT_LIMIT),
    )
    .await;
    control.set_stats(None);
    files.session_ended(&control);
    clipboard.session_ended(&control);

    let reason = match &outcome {
        Ok(SessionOutcome::Lost(_)) => SessionEndReason::NetworkLost,
        _ => SessionEndReason::UserStopped,
    };
    let _ = connection
        .outgoing
        .send(SignalingMessage::SessionEnd { reason })
        .await;
    // A failed stop must not hide how the cast really ended: a lost session has
    // to reconnect, and a user Stop has to stay a Stop.
    if let Err(e) = pipeline.stop() {
        warn!(%e, "Could not stop the sender pipeline cleanly");
    }

    outcome
}

/// What is being sent: the screen (with sound if asked) or only the sound.
enum Media {
    Screen(SenderPipeline),
    Sound(SoundSenderPipeline),
}

/// Sets the connection up for data, before the offer is made.
///
/// The base channel puts a data section in the offer, so that channels for
/// abilities can be opened later with no new offer. Nothing has been granted,
/// so every channel the receiver opens is closed.
///
/// Only when both ends can carry data. A receiver without the SCTP elements
/// that is offered a data section connects and then gets no media at all, so
/// it says in `SessionAccept` whether it has them. Without data channels the
/// cast goes on as before, and abilities are not available.
///
/// A failure here is logged and the cast goes on without data channels:
/// showing the screen must not depend on them.
fn open_base_data_channel(webrtcbin: &gstreamer::Element, receiver_takes_data: bool) -> bool {
    use gstreamer::prelude::*;

    let (channels_tx, _channels) = mpsc::unbounded_channel();
    openplay_pipeline::accept_data_channels(webrtcbin, |_label| false, channels_tx);

    if !receiver_takes_data {
        info!("The receiver cannot carry data channels; casting without them");
        return false;
    }
    if !openplay_pipeline::data_channels_available() {
        warn!("The GStreamer SCTP plugin is missing; casting without data channels");
        return false;
    }

    // webrtcbin makes no channel while it is in the NULL state.
    if let Err(e) = webrtcbin.set_state(gstreamer::State::Ready) {
        warn!(%e, "Could not prepare webrtcbin for data channels; casting without them");
        return false;
    }
    match openplay_pipeline::create_data_channel(webrtcbin, openplay_pipeline::BASE_CHANNEL_LABEL) {
        // The handle is dropped; the channel itself lives with the connection.
        Ok(_) => true,
        Err(e) => {
            warn!(%e, "Could not open the base data channel; casting without data channels");
            false
        }
    }
}

impl Media {
    fn webrtcbin(&self) -> &gstreamer::Element {
        match self {
            Media::Screen(p) => p.webrtcbin(),
            Media::Sound(p) => p.webrtcbin(),
        }
    }

    fn counters(&self) -> Arc<StreamCounters> {
        match self {
            Media::Screen(p) => p.counters(),
            Media::Sound(p) => p.counters(),
        }
    }

    /// What the stats line says is encoding.
    fn label(&self) -> &'static str {
        match self {
            Media::Screen(p) => p.encoder_type().label(),
            Media::Sound(_) => "Sound only",
        }
    }

    fn start(&self) -> anyhow::Result<()> {
        match self {
            Media::Screen(p) => p.start(),
            Media::Sound(p) => p.start(),
        }
    }

    fn stop(&self) -> anyhow::Result<()> {
        match self {
            Media::Screen(p) => p.stop(),
            Media::Sound(p) => p.stop(),
        }
    }

    fn setup_bus_watch<F>(&self, callback: F) -> anyhow::Result<()>
    where
        F: Fn(&gstreamer::Bus, &gstreamer::Message) -> gstreamer::BusSyncReply
            + Send
            + Sync
            + 'static,
    {
        match self {
            Media::Screen(p) => p.setup_bus_watch(callback),
            Media::Sound(p) => p.setup_bus_watch(callback),
        }
    }

    fn is_sound(&self) -> bool {
        matches!(self, Media::Sound(_))
    }

    /// There is no picture to give a keyframe to in Sound Only.
    fn request_keyframe(&self) {
        if let Media::Screen(p) = self {
            p.request_keyframe();
        }
    }

    /// How often keyframes must come depends on the receiver's answer
    /// (see `SenderPipeline::receiver_repairs_losses`). No picture in Sound Only.
    fn receiver_repairs_losses(&self, answer_sdp: &str) {
        if let Media::Screen(p) = self {
            p.receiver_repairs_losses(answer_sdp);
        }
    }

    /// There is no video bitrate to change in Sound Only.
    fn set_bitrate(&self, kbps: u32) {
        if let Media::Screen(p) = self {
            p.set_bitrate(kbps);
        }
    }
}

/// Whether a failure is a Sound Only session lost before any media flowed,
/// which is counted (see `EarlyFailures`). Video behaviour is not changed.
fn lost_before_media(is_sound: bool, media_flowed: bool) -> bool {
    is_sound && !media_flowed
}

/// How long a dropped media link may take to come back before the cast is given up.
const LINK_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// Passes SDP and ICE both ways till the cast ends.
///
/// It runs only once the receiver has let us in, so a `BitrateHint` seen here
/// comes from the receiver we are casting to, after approval. One that comes
/// earlier is dropped by `wait_for_session_accept`.
#[allow(clippy::too_many_arguments)]
async fn drive_session(
    pipeline: &Media,
    peer: &WebRtcPeer,
    ceiling_kbps: u32,
    connection: &mut Connection,
    webrtc_rx: &mut mpsc::UnboundedReceiver<WebRtcEvent>,
    meter: &mut StatsMeter,
    files: &mut FileSender,
    clipboard: &mut ClipboardSharer,
    control: &CastControl,
    status: &mpsc::UnboundedSender<&'static str>,
    // Reach only: when to give up on a direct connection. `None` once there is one.
    mut direct_by: Option<std::time::Instant>,
) -> anyhow::Result<SessionOutcome> {
    let Connection {
        outgoing, incoming, ..
    } = connection;
    let lost = |reason: &str| Ok(SessionOutcome::Lost(reason.to_string()));
    // Whether any media has flowed: the link came up, or sound was counted.
    let mut connected_once = false;
    // A WebRTC "disconnected" is often a short Wi-Fi blip that recovers by itself,
    // so wait a little before giving up on the session. "Failed" ends it at once.
    let mut dropped_at: Option<std::time::Instant> = None;
    let mut every_second = tokio::time::interval(std::time::Duration::from_secs(1));
    every_second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if control.is_stopped() {
            info!("OpenPlay casting stopped by user");
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }
        // Quick Send: take a new request or a Cancel, and send what can go now.
        files.step(control, outgoing, pipeline.webrtcbin());
        clipboard.step(control, outgoing);
        // Short while frames wait for a busy files channel, else 250 ms.
        let look_again = files.retry_after();

        tokio::select! {
            event = files.next() => {
                files.on_event(event, control, outgoing, pipeline.webrtcbin());
            }
            event = clipboard.next() => clipboard.on_event(event, control),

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
                        connected_once = true;
                        direct_by = None;
                        dropped_at = None;
                        // Do not make the receiver wait for the next regular keyframe.
                        pipeline.request_keyframe();
                        control.mark_streaming();
                        let _ = status.send(STATUS_STREAMING);
                    }
                    WebRtcEvent::Disconnected => {
                        info!("Media session disconnected — waiting to see if it recovers");
                        dropped_at.get_or_insert_with(std::time::Instant::now);
                    }
                    WebRtcEvent::Failed(reason) if direct_by.is_some() && no_way_found(&reason) => {
                        warn!(%reason, "No direct connection");
                        anyhow::bail!(NO_DIRECT);
                    }
                    WebRtcEvent::Failed(reason) => {
                        let flowed = connected_once || pipeline.counters().audio_bytes() > 0;
                        return if lost_before_media(pipeline.is_sound(), flowed) {
                            Ok(SessionOutcome::LostEarly(reason))
                        } else {
                            lost(&reason)
                        };
                    }
                }
            }

            message = incoming.recv() => match message {
                Some(SignalingMessage::SdpAnswer { sdp }) => {
                    peer.set_remote_description(SdpKind::Answer, &sdp)
                        .map_err(|e| anyhow::anyhow!("Receiver sent an unusable answer: {e}"))?;
                    pipeline.receiver_repairs_losses(&sdp);
                }
                Some(SignalingMessage::IceCandidate { candidate, sdp_mline_index, .. }) => {
                    peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                }
                Some(SignalingMessage::IceComplete) => {
                    debug!("Receiver finished gathering ICE candidates");
                }
                Some(SignalingMessage::BitrateHint { target_kbps, reason }) => {
                    // Never above what we started at, never below a usable
                    // stream, whatever the receiver asks.
                    let floor = openplay_common::MIN_BITRATE_KBPS;
                    let kbps = target_kbps.clamp(floor, ceiling_kbps.max(floor));
                    info!(target_kbps, kbps, ?reason, "Receiver asked for a new bitrate");
                    pipeline.set_bitrate(kbps);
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
                // The receiver's answer to our request to send files, or its Stop.
                Some(SignalingMessage::Ability(ability))
                    if FileSender::handles(&ability.kind, &ability.action) =>
                {
                    files.on_ability(&ability.action, control);
                }
                // The receiver's answer about sharing clipboards, or its Stop.
                Some(SignalingMessage::Ability(ability))
                    if ClipboardSharer::handles(&ability.kind, &ability.action) =>
                {
                    clipboard.on_ability(&ability.action, control, pipeline.webrtcbin());
                }
                // Nothing may be asked of this sender: a request from the
                // receiver gets "unsupported", so it is not left waiting.
                Some(SignalingMessage::Ability(ability)) => {
                    if let Some(answer) = ability.unsupported_reply() {
                        debug!(kind = %ability.kind, "Ability asked for; not supported yet");
                        // Never wait here. A receiver that floods requests and
                        // stops reading would fill the queue, and a wait would
                        // stop this loop from seeing Stop or a lost link.
                        match outgoing.try_send(answer) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                debug!("Signaling queue is full; not answering an ability request");
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                return lost("Receiver closed the connection");
                            }
                        }
                    }
                }
                Some(other) => {
                    debug!(msg = ?std::mem::discriminant(&other), "Unhandled signaling message");
                }
                None => return lost("Receiver closed the connection"),
            },

            _ = every_second.tick() => {
                // ICE does not always say that it found no way.
                if direct_by.is_some_and(|by| std::time::Instant::now() >= by) {
                    anyhow::bail!(NO_DIRECT);
                }
                if dropped_at.is_some_and(|at| at.elapsed() >= LINK_GRACE) {
                    return lost("Media session disconnected");
                }
                control.set_stats(Some(meter.sample()));
                // No problem if a ping is lost, the next one goes after one second.
                let _ = outgoing.try_send(SignalingMessage::Ping {
                    timestamp_ms: now_millis(),
                });
            }

            _ = tokio::time::sleep(look_again) => {}
        }
    }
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
mod tests {
    use super::lost_before_media;

    #[test]
    fn only_a_sound_session_with_no_media_counts_as_an_early_loss() {
        assert!(lost_before_media(true, false));
        assert!(!lost_before_media(true, true));
        assert!(!lost_before_media(false, false), "video is left alone");
        assert!(!lost_before_media(false, true));
    }
}
