//! One approved session: the media pipeline and the WebRTC offer/ICE loop.
//!
//! A session for files only (Quick Send without a cast) has a pipeline with
//! no media, and ends by itself when its file transfer is over.

use super::*;

use std::sync::atomic::{AtomicBool, Ordering};

use super::clipboard::ClipboardSharer;
use super::connect::Connection;
use super::files::FileSender;
use super::handshake::{wait_for_session_accept, Admission, Handshake};
use super::identity::{sanitise_display_name, sender_id, PAIRED_FILE, SENDER_ID_FILE};
use super::link::LinkSharer;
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
    // A different id for each receiver, so two receivers cannot link this
    // sender (see `pairing::sender_id_for`).
    let id = pairing::sender_id_for(
        &sender_id(data_dir.join(SENDER_ID_FILE)),
        &connection.fingerprint,
    );
    let request = session_request(&settings, &capture_config, id, secret.is_some());
    let request_sent = connection.outgoing.send(request).await;
    if request_sent.is_err() {
        return Ok(SessionOutcome::NotStarted(
            "Signaling closed before the session request was sent".to_string(),
        ));
    }

    // "Waiting for Allow" is said by the handshake, once the receiver has
    // been quiet for a moment: a refusal that comes at once is told first.
    let handshake = Handshake {
        fingerprint: &connection.fingerprint,
        secret,
        store: store.as_ref(),
        control: &control,
        status: &status,
        files_only: settings.files_only,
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
    } else if !settings.second_screen {
        // A desktop receiver does not say its screen. A whole Retina screen
        // sent as it is (3420x2224) came out green on a laptop.
        capture_config.fit_unsaid_screen();
        info!(
            max_height = ?capture_config.max_height,
            "The receiver did not say its screen; picture kept within 1920x1080"
        );
    }

    // Use the GPU only now, after we are let in. Sound Only never does, and
    // neither does a files-only session, which has no media at all.
    let pipeline = if settings.files_only {
        Media::Files(DataOnlyPipeline::new()?)
    } else if settings.sound_only {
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
    // Set once the end of the session has been told by either end. What the
    // connection says while it is taken apart is then no fault.
    let end_told = Arc::new(AtomicBool::new(false));
    if let Err(e) = pipeline.setup_bus_watch(openplay_pipeline::bus_handler_with_events_until(
        webrtc_tx.clone(),
        Arc::clone(&end_told),
    )) {
        warn!(%e, "Could not watch the sender pipeline bus");
    }
    let (peer, can_carry_data) = if settings.files_only {
        let Some(peer) = start_files_only(&pipeline, receiver_takes_data, webrtc_tx)? else {
            // Files are all this session is for. Let the receiver go at once.
            let _ = connection
                .outgoing
                .send(SignalingMessage::SessionEnd {
                    reason: SessionEndReason::UserStopped,
                })
                .await;
            anyhow::bail!(no_data_channels_text(receiver_takes_data));
        };
        (peer, true)
    } else {
        let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, webrtc_tx);
        if let Some(stun) = target.stun() {
            peer.set_stun_server(stun);
        }
        let can_carry_data = open_base_data_channel(pipeline.webrtcbin(), receiver_takes_data);
        // Playing the pipeline makes webrtcbin ask for negotiation, which gives the offer.
        pipeline.start()?;
        (peer, can_carry_data)
    };
    let mut files = FileSender::new(can_carry_data, &control);
    // Nothing but the files is shared in a files-only session.
    let mut clipboard = ClipboardSharer::new(can_carry_data && !settings.files_only);
    let mut link = LinkSharer::new(can_carry_data && !settings.files_only);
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
        &mut link,
        &control,
        &status,
        target
            .is_reach()
            .then(|| std::time::Instant::now() + DIRECT_LIMIT),
        pipeline
            .is_screen()
            .then(|| std::time::Instant::now() + FIRST_PICTURE_LIMIT),
    )
    .await;
    // The receiver said the session is over, or Stop was pressed here and
    // the receiver is told just below.
    if matches!(outcome, Ok(SessionOutcome::Ended)) || control.is_stopped() {
        end_told.store(true, Ordering::Relaxed);
    }
    control.set_stats(None);
    files.session_ended(&control);
    clipboard.session_ended(&control);
    link.session_ended(&control);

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

/// The session request. One for files only names no codec and no picture:
/// a receiver that does not know `files_only` then finds no codec it shares
/// and refuses, before its user is asked about a screen nobody is sending.
fn session_request(
    settings: &CastSettings,
    capture_config: &CaptureConfig,
    sender_id: String,
    paired: bool,
) -> SignalingMessage {
    let capabilities = if settings.files_only {
        Capabilities {
            video_codecs: Vec::new(),
            audio_codecs: Vec::new(),
            max_resolution: None,
            max_framerate: None,
            supports_cursor: false,
        }
    } else {
        Capabilities {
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
        }
    };
    SignalingMessage::SessionRequest {
        sender_id,
        display_name: sanitise_display_name(&settings.display_name),
        protocol_version: openplay_common::PROTOCOL_VERSION,
        capabilities,
        paired,
        files_only: settings.files_only,
    }
}

/// Starts a pipeline with no media and asks for its one offer. `None` when
/// the base data channel could not be made, and so no file can be sent.
///
/// The order is not the one of a cast. With no media pad, `webrtcbin` asks
/// for negotiation the moment the base channel exists, before the pipeline
/// plays, and an offer made that early often has no data section at all
/// (about one in ten on GStreamer 1.28, more when nothing else is running).
/// The receiver ends a files-only session on such an offer, and answers no
/// second one. So nobody listens while the channel is made: the peer is
/// attached once the pipeline plays, and the offer is asked for by hand.
fn start_files_only(
    pipeline: &Media,
    receiver_takes_data: bool,
    events: mpsc::UnboundedSender<WebRtcEvent>,
) -> anyhow::Result<Option<WebRtcPeer>> {
    if !open_base_data_channel(pipeline.webrtcbin(), receiver_takes_data) {
        return Ok(None);
    }
    pipeline.start()?;
    let peer = WebRtcPeer::new_offering_by_hand(pipeline.webrtcbin(), events);
    peer.create_offer();
    Ok(Some(peer))
}

/// Why a files-only session cannot go on: which end has no data channels.
fn no_data_channels_text(receiver_takes_data: bool) -> &'static str {
    if receiver_takes_data {
        "Files cannot be sent: this computer could not open a connection for them"
    } else {
        "Files cannot be sent to this receiver: it cannot carry them"
    }
}

/// What is being sent: the screen (with sound if asked), only the sound, or
/// no media at all (Quick Send without a cast).
enum Media {
    Screen(SenderPipeline),
    Sound(SoundSenderPipeline),
    Files(DataOnlyPipeline),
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
            Media::Files(p) => p.webrtcbin(),
        }
    }

    fn counters(&self) -> Arc<StreamCounters> {
        match self {
            Media::Screen(p) => p.counters(),
            Media::Sound(p) => p.counters(),
            // No media, so nothing is ever counted.
            Media::Files(_) => Arc::default(),
        }
    }

    /// What the stats line says is encoding.
    fn label(&self) -> &'static str {
        match self {
            Media::Screen(p) => p.encoder_type().label(),
            Media::Sound(_) => CastStats::SOUND_ONLY,
            Media::Files(_) => "Files only",
        }
    }

    fn start(&self) -> anyhow::Result<()> {
        match self {
            Media::Screen(p) => p.start(),
            Media::Sound(p) => p.start(),
            Media::Files(p) => p.start(),
        }
    }

    fn stop(&self) -> anyhow::Result<()> {
        match self {
            Media::Screen(p) => p.stop(),
            Media::Sound(p) => p.stop(),
            Media::Files(p) => p.stop(),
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
            Media::Files(p) => p.setup_bus_watch(callback),
        }
    }

    fn is_sound(&self) -> bool {
        matches!(self, Media::Sound(_))
    }

    /// A cast with a picture.
    fn is_screen(&self) -> bool {
        matches!(self, Media::Screen(_))
    }

    /// Quick Send without a cast: the session lasts as long as its files.
    fn is_files(&self) -> bool {
        matches!(self, Media::Files(_))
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

/// How long a screen cast may take to make its offer before the person is
/// told that no picture comes. The offer needs the first encoded picture, which
/// normally takes well under a second (0.2 to 0.4 s on a Mac, 31 December 2026).
const FIRST_PICTURE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Passes SDP and ICE both ways till the cast ends.
///
/// `first_picture_by`: when to say that the screen gives no picture, for a
/// cast with a picture. Nothing is given up then: the wait goes on.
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
    link: &mut LinkSharer,
    control: &CastControl,
    status: &mpsc::UnboundedSender<&'static str>,
    // Reach only: when to give up on a direct connection. `None` once there is one.
    mut direct_by: Option<std::time::Instant>,
    mut first_picture_by: Option<std::time::Instant>,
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
            info!(why = why_stopped(control), "OpenPlay cast is over");
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }
        // Quick Send: take a new request or a Cancel, and send what can go now.
        files.step(control, outgoing, pipeline.webrtcbin());
        // A files-only session was approved for these files. Once they are
        // sent, or are not going to be, it ends: no approved connection is
        // left open with nobody watching it.
        if pipeline.is_files() && !control.file_send().is_active() {
            info!("The file transfer is over; closing the files-only session");
            return Ok(SessionOutcome::Ended);
        }
        clipboard.step(control, outgoing);
        link.step(control, outgoing);
        // Short while frames wait for a busy files channel, else 250 ms.
        let look_again = files.retry_after();

        tokio::select! {
            event = files.next() => {
                files.on_event(event, control, outgoing, pipeline.webrtcbin());
            }
            event = clipboard.next() => clipboard.on_event(event, control),
            event = link.next() => link.on_event(event, control),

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
                        first_picture_by = None;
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
                    WebRtcEvent::Connected if pipeline.is_files() => {
                        info!("Files-only session connected");
                        connected_once = true;
                        direct_by = None;
                        dropped_at = None;
                        // Nothing is shared, so the clock of a time limit
                        // does not start.
                        let _ = status.send(STATUS_FILES_CONNECTED);
                        // Only now are the chosen files taken, so the
                        // receiver is asked, and the `files` channel made,
                        // on a link that is up, as in a live cast. A device
                        // that is always allowed is granted at once, and a
                        // channel made before the answer is not tried.
                        control.release_queued_files();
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
                    // A transfer that was over would have ended the session
                    // from this side first, so this one was cut short.
                    if pipeline.is_files() {
                        return lost("The receiver closed the connection before the files were sent");
                    }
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
                // The receiver's answer about Pick Up, or its Stop.
                Some(SignalingMessage::Ability(ability))
                    if LinkSharer::handles(&ability.kind, &ability.action) =>
                {
                    link.on_ability(&ability.action, control, pipeline.webrtcbin());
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
                // Without a first picture there is no offer, and without this
                // the cast would wait in silence.
                if first_picture_by.is_some_and(|by| std::time::Instant::now() >= by) {
                    first_picture_by = None;
                    warn!(
                        waited_s = FIRST_PICTURE_LIMIT.as_secs(),
                        "The screen capture gave no picture, so no offer was made yet"
                    );
                    let _ = status.send(STATUS_NO_PICTURE);
                }
                // No picture and no sound: no figures to show.
                if !pipeline.is_files() {
                    control.set_stats(Some(meter.sample()));
                }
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
    //! The session loop of a files-only session against a real `webrtcbin`
    //! pair in one process: this file's own `drive_session` on the sending
    //! end, and on the other a `ReceiverPipeline` with the receiving engine
    //! of `openplay-abilities`. The test plays the receiver's signaling and
    //! its people. This says nothing about two machines.

    use super::*;
    use gstreamer as gst;
    use openplay_abilities::input::Millis;
    use openplay_abilities::quick_send::{
        Limits, Outbox, QuickSend, Receiver, ReceiverEvent, FILES_CHANNEL_LABEL,
    };
    use openplay_abilities::{Abilities, Ability, Scope};
    use openplay_pipeline::{
        accept_data_channels, DataChannelEvent, OpenedChannel, ReceiverPipeline, BASE_CHANNEL_LABEL,
    };
    use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use crate::control::FileSend;

    const DEADLINE: Duration = Duration::from_secs(60);

    #[test]
    fn only_a_sound_session_with_no_media_counts_as_an_early_loss() {
        assert!(lost_before_media(true, false));
        assert!(!lost_before_media(true, true));
        assert!(!lost_before_media(false, false), "video is left alone");
        assert!(!lost_before_media(false, true));
    }

    /// A screen that never gives a picture, as a Mac's extra display did to
    /// GStreamer's own source: no offer can be made. The person must be told,
    /// in words that do not end the cast, and Stop must still end it at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cast_with_no_picture_says_so_and_still_stops_at_once() {
        use gst::prelude::Cast as _;

        gst::init().expect("GStreamer init");
        let silent = gstreamer_app::AppSrc::builder()
            .is_live(true)
            .format(gst::Format::Time)
            .build();
        let screen = SenderPipeline::with_source(
            silent.upcast(),
            &sound_only_capture_config(30),
            EncoderType::X264,
            2_000,
        )
        .expect("sender pipeline");
        let pipeline = Media::Screen(screen);
        let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel();
        let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Offerer, webrtc_tx);
        pipeline.start().expect("start the sender");

        let control = CastControl::new(None);
        let (outgoing, mut to_receiver) = mpsc::channel(64);
        let (_from_receiver, incoming) = mpsc::channel(64);
        let mut connection = Connection {
            outgoing,
            incoming,
            fingerprint: "aabb".to_string(),
        };
        let (status, mut status_rx) = mpsc::unbounded_channel();
        let mut meter = StatsMeter::new(pipeline.counters(), pipeline.label());
        let mut files = FileSender::new(false, &control);
        let mut clipboard = ClipboardSharer::new(false);
        let mut link = LinkSharer::new(false);

        let stopper = control.clone();
        let watch = tokio::spawn(async move {
            // The notice comes first, and only then is Stop pressed.
            let said = tokio::time::timeout(DEADLINE, status_rx.recv()).await;
            let asked = Instant::now();
            stopper.stop();
            (said, asked)
        });
        let outcome = tokio::time::timeout(
            DEADLINE,
            drive_session(
                &pipeline,
                &peer,
                2_000,
                &mut connection,
                &mut webrtc_rx,
                &mut meter,
                &mut files,
                &mut clipboard,
                &mut link,
                &control,
                &status,
                None,
                Some(Instant::now() + Duration::from_secs(1)),
            ),
        )
        .await
        .expect("the session did not return after Stop");
        let returned = Instant::now();
        let (said, asked) = watch.await.unwrap();

        assert_eq!(said.expect("no notice was given"), Some(STATUS_NO_PICTURE));
        let error = outcome.expect_err("a stopped cast is an error to its caller");
        assert!(error.to_string().contains("stopped by user"), "{error}");
        assert!(
            returned.duration_since(asked) < Duration::from_secs(2),
            "Stop took {:?}",
            returned.duration_since(asked)
        );
        // Nothing but pings went to the receiver: there was no offer to send.
        while let Ok(message) = to_receiver.try_recv() {
            assert!(
                matches!(message, SignalingMessage::Ping { .. }),
                "{message:?}"
            );
        }
        pipeline.stop().expect("stop the sender");
    }

    fn settings(files_only: bool) -> CastSettings {
        CastSettings {
            bitrate_kbps: 6_000,
            framerate: 30,
            force_sw_encode: false,
            display_name: "Laptop".to_string(),
            share_audio: true,
            crop: Crop::default(),
            max_height: None,
            second_screen: false,
            second_screen_size: None,
            sound_only: false,
            files_only,
        }
    }

    /// A receiver from before `files_only` must find nothing it can show, so
    /// that it refuses before asking its user about a screen.
    #[test]
    fn a_files_only_request_names_no_codec_and_a_cast_request_is_as_before() {
        let capture = sound_only_capture_config(30);
        let files = settings(true).effective();
        let SignalingMessage::SessionRequest {
            capabilities,
            files_only,
            paired,
            protocol_version,
            ..
        } = session_request(&files, &capture, "id".into(), true)
        else {
            panic!("not a session request");
        };
        assert!(files_only);
        assert!(capabilities.video_codecs.is_empty());
        assert!(capabilities.audio_codecs.is_empty());
        assert_eq!(capabilities.max_resolution, None);
        assert!(paired, "a remembered device still says so");
        assert_eq!(protocol_version, openplay_common::PROTOCOL_VERSION);

        let mut capture = capture;
        capture.size_known = true;
        let cast = settings(false).effective();
        assert_eq!(
            session_request(&cast, &capture, "id".into(), false),
            SignalingMessage::SessionRequest {
                sender_id: "id".into(),
                display_name: "Laptop".into(),
                protocol_version: openplay_common::PROTOCOL_VERSION,
                capabilities: Capabilities {
                    video_codecs: vec!["h264".to_string()],
                    audio_codecs: vec!["opus".to_string()],
                    max_resolution: Some(Resolution {
                        width: 1920,
                        height: 1080,
                    }),
                    max_framerate: Some(30),
                    supports_cursor: true,
                },
                paired: false,
                files_only: false,
            }
        );
    }

    #[test]
    fn a_files_only_session_without_data_channels_says_which_end_lacks_them() {
        assert!(no_data_channels_text(false).contains("this receiver"));
        assert!(no_data_channels_text(true).contains("this computer"));
    }

    /// The sending end of a files-only session, built as
    /// `run_openplay_pipeline` builds it after the receiver let it in.
    struct FilesSession {
        pipeline: Media,
        peer: WebRtcPeer,
        webrtc_rx: mpsc::UnboundedReceiver<WebRtcEvent>,
        connection: Connection,
        /// What the session sends on signaling.
        to_receiver: mpsc::Receiver<SignalingMessage>,
        /// Where the receiver's signaling is put.
        from_receiver: mpsc::Sender<SignalingMessage>,
        files: FileSender,
        control: CastControl,
        status: mpsc::UnboundedSender<&'static str>,
        status_rx: mpsc::UnboundedReceiver<&'static str>,
    }

    impl FilesSession {
        /// `paths` are chosen before there is a session, as in the window.
        fn start(paths: Vec<PathBuf>) -> Self {
            gst::init().expect("GStreamer init");
            for element in ["nicesrc", "sctpenc", "sctpdec"] {
                assert!(
                    gst::ElementFactory::find(element).is_some(),
                    "the `{element}` GStreamer element is missing"
                );
            }
            let control = CastControl::new(None);
            control.queue_files(paths);

            let pipeline = Media::Files(DataOnlyPipeline::new().expect("data-only pipeline"));
            let (webrtc_tx, webrtc_rx) = mpsc::unbounded_channel();
            let peer = start_files_only(&pipeline, true, webrtc_tx)
                .expect("start the sender")
                .expect("the base data channel");
            let files = FileSender::new(true, &control);

            let (outgoing, to_receiver) = mpsc::channel(64);
            let (from_receiver, incoming) = mpsc::channel(64);
            let (status, status_rx) = mpsc::unbounded_channel();
            Self {
                pipeline,
                peer,
                webrtc_rx,
                connection: Connection {
                    outgoing,
                    incoming,
                    fingerprint: "aabb".to_string(),
                },
                to_receiver,
                from_receiver,
                files,
                control,
                status,
                status_rx,
            }
        }

        /// Runs the session loop till it returns, with `receiver` playing
        /// the other end for every message the session sends.
        async fn run(
            &mut self,
            mut receiver: impl FnMut(Option<SignalingMessage>, &mpsc::Sender<SignalingMessage>),
        ) -> anyhow::Result<SessionOutcome> {
            let mut meter = StatsMeter::new(self.pipeline.counters(), self.pipeline.label());
            let mut clipboard = ClipboardSharer::new(false);
            let mut link = LinkSharer::new(false);
            let session = drive_session(
                &self.pipeline,
                &self.peer,
                0,
                &mut self.connection,
                &mut self.webrtc_rx,
                &mut meter,
                &mut self.files,
                &mut clipboard,
                &mut link,
                &self.control,
                &self.status,
                None,
                None,
            );
            tokio::pin!(session);
            let run = async {
                loop {
                    tokio::select! {
                        outcome = &mut session => return outcome,
                        Some(message) = self.to_receiver.recv() => {
                            receiver(Some(message), &self.from_receiver);
                        }
                        // The receiver also acts when nothing was sent to it.
                        _ = tokio::time::sleep(Duration::from_millis(5)) => {
                            receiver(None, &self.from_receiver);
                        }
                    }
                }
            };
            tokio::time::timeout(DEADLINE, run)
                .await
                .unwrap_or_else(|_| panic!("timed out at {:?}", self.control.file_send()))
        }

        /// The status lines the card was given.
        fn status_lines(&mut self) -> Vec<&'static str> {
            std::iter::from_fn(|| self.status_rx.try_recv().ok()).collect()
        }
    }

    fn files_to_send() -> (tempfile::TempDir, Vec<PathBuf>, Vec<u8>) {
        let source = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..1_500_000u32).map(|i| (i % 249) as u8).collect();
        let folder = source.path().join("Trip");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("big.bin"), &big).unwrap();
        std::fs::write(source.path().join("note.txt"), b"hello").unwrap();
        let paths = vec![source.path().join("note.txt"), folder];
        (source, paths, big)
    }

    fn ability(action: AbilityAction) -> SignalingMessage {
        SignalingMessage::Ability(AbilityMessage::new(FILES_CHANNEL_LABEL, action))
    }

    /// The receiving end: a real pipeline, which lets `files` in only after
    /// its user allowed it.
    struct ReceivingEnd {
        pipeline: ReceiverPipeline,
        peer: WebRtcPeer,
        events: mpsc::UnboundedReceiver<WebRtcEvent>,
        files_allowed: Arc<AtomicBool>,
        incoming: mpsc::UnboundedReceiver<OpenedChannel>,
        channels: Vec<OpenedChannel>,
        /// Every offer the sender made.
        offers: Vec<String>,
    }

    impl ReceivingEnd {
        fn start() -> Self {
            gst::init().expect("GStreamer init");
            let pipeline = ReceiverPipeline::new().expect("receiver pipeline");
            let files_allowed = Arc::new(AtomicBool::new(false));
            let allowed = Arc::clone(&files_allowed);
            let (incoming_tx, incoming) = mpsc::unbounded_channel::<OpenedChannel>();
            accept_data_channels(
                pipeline.webrtcbin(),
                move |label| {
                    label == BASE_CHANNEL_LABEL
                        || (label == FILES_CHANNEL_LABEL && allowed.load(Ordering::SeqCst))
                },
                incoming_tx,
            );
            let (events_tx, events) = mpsc::unbounded_channel::<WebRtcEvent>();
            let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Answerer, events_tx);
            pipeline.start().expect("start receiver");
            Self {
                pipeline,
                peer,
                events,
                files_allowed,
                incoming,
                channels: Vec::new(),
                offers: Vec::new(),
            }
        }

        /// The SDP and ICE part of the receiver's signaling.
        fn negotiate(
            &mut self,
            message: &Option<SignalingMessage>,
            reply: &mpsc::Sender<SignalingMessage>,
        ) {
            match message {
                Some(SignalingMessage::SdpOffer { sdp }) => {
                    // As the receiver does: only the first offer is answered.
                    if self.offers.is_empty() {
                        self.peer
                            .set_remote_description(SdpKind::Offer, sdp)
                            .expect("offer accepted");
                    }
                    self.offers.push(sdp.clone());
                }
                Some(SignalingMessage::IceCandidate {
                    candidate,
                    sdp_mline_index,
                    ..
                }) => self
                    .peer
                    .add_ice_candidate(sdp_mline_index.unwrap_or(0), candidate),
                _ => {}
            }
            while let Ok(event) = self.events.try_recv() {
                match event {
                    WebRtcEvent::LocalDescription { sdp, .. } => {
                        reply.try_send(SignalingMessage::SdpAnswer { sdp }).unwrap();
                    }
                    WebRtcEvent::IceCandidate {
                        sdp_mline_index,
                        candidate,
                    } => reply
                        .try_send(SignalingMessage::IceCandidate {
                            candidate,
                            sdp_mid: None,
                            sdp_mline_index: Some(sdp_mline_index),
                        })
                        .unwrap(),
                    WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                    _ => {}
                }
            }
            while let Ok(opened) = self.incoming.try_recv() {
                self.channels.push(opened);
            }
        }
    }

    impl Drop for ReceivingEnd {
        fn drop(&mut self) {
            self.pipeline.stop().ok();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn files_chosen_before_the_session_are_sent_and_then_the_session_ends() {
        let (_source, paths, big) = files_to_send();
        let mut session = FilesSession::start(paths);
        assert_eq!(session.control.file_send(), FileSend::Preparing);
        let mut receiver = ReceivingEnd::start();

        // The receiving engine, with a person who allows and accepts. The
        // Allow comes at once, as from a device that is always allowed.
        let downloads = tempfile::tempdir().unwrap();
        let mut abilities =
            Abilities::new(PairedStore::new(PathBuf::from("/nonexistent/paired.json")));
        let prompt = abilities
            .request("dev", "Laptop", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        let mut rules = QuickSend::new(Limits::default());
        let mut engine = Receiver::new(downloads.path(), "dev", "Laptop");
        let mut reply_box = Outbox::new();
        let started = Instant::now();
        let mut asked = 0;
        let mut received_done = false;

        let outcome = session
            .run(|message, reply| {
                receiver.negotiate(&message, reply);
                // "Allow this device to send you files?": yes.
                if let Some(SignalingMessage::Ability(asks)) = message {
                    assert_eq!(asks, AbilityMessage::new("files", AbilityAction::Request));
                    asked += 1;
                    receiver.files_allowed.store(true, Ordering::SeqCst);
                    reply.try_send(ability(AbilityAction::Grant)).unwrap();
                }
                for (data, events) in &mut receiver.channels {
                    if data.label() != FILES_CHANNEL_LABEL {
                        continue;
                    }
                    while let Some(event) = events.try_recv() {
                        let DataChannelEvent::Message(frame) = event else {
                            continue;
                        };
                        let now = Millis(started.elapsed().as_millis() as u64);
                        match engine.on_frame(&mut rules, &abilities, &frame, now) {
                            // "Accept these files?": yes.
                            ReceiverEvent::Offer(_) => {
                                engine.decide(&mut rules, &abilities, true, now);
                            }
                            ReceiverEvent::Done { .. } => received_done = true,
                            ReceiverEvent::Nothing | ReceiverEvent::FileSaved { .. } => {}
                            other => panic!("receiver: {other:?}"),
                        }
                    }
                    reply_box.flush_receiver(&mut engine, data);
                }
            })
            .await;

        // The transfer reached its final state, so the session ended itself.
        assert!(matches!(outcome, Ok(SessionOutcome::Ended)), "{outcome:?}");
        assert_eq!(session.control.file_send(), FileSend::Sent { files: 2 });
        assert!(received_done);
        assert_eq!(asked, 1);
        assert_eq!(
            std::fs::read(downloads.path().join("Trip/big.bin")).unwrap(),
            big
        );
        assert_eq!(
            std::fs::read(downloads.path().join("note.txt")).unwrap(),
            b"hello"
        );

        // One offer, with data and no media: the receiver answers only the
        // first, and ends a files-only session that offers anything else.
        let offers = &receiver.offers;
        assert_eq!(offers.len(), 1, "exactly one offer");
        assert!(offers[0].contains("m=application"));
        assert!(!offers[0].contains("m=video") && !offers[0].contains("m=audio"));

        // The card never said it was casting, and showed no figures.
        let lines = session.status_lines();
        assert!(lines.contains(&STATUS_FILES_CONNECTED), "{lines:?}");
        assert!(!lines.contains(&STATUS_STREAMING), "{lines:?}");
        assert_eq!(session.control.stats(), None);
        assert_eq!(session.control.time_left(), None);
    }

    /// Every way the transfer can end without the files ends the session as
    /// well.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_files_only_session_ends_when_the_files_are_not_going_to_be_sent() {
        // The receiver's user did not allow files.
        let (_source, paths, _) = files_to_send();
        let mut session = FilesSession::start(paths);
        let mut receiver = ReceivingEnd::start();
        let outcome = session
            .run(|message, reply| {
                receiver.negotiate(&message, reply);
                if let Some(SignalingMessage::Ability(_)) = message {
                    let reason = AbilityDenyReason::Denied;
                    reply
                        .try_send(ability(AbilityAction::Deny { reason }))
                        .unwrap();
                }
            })
            .await;
        assert!(matches!(outcome, Ok(SessionOutcome::Ended)), "{outcome:?}");
        assert_eq!(
            session.control.file_send(),
            FileSend::NotSent("Sending files was not allowed on the receiver.".into())
        );

        // Nothing readable was chosen: no question is put to the receiver.
        let mut session = FilesSession::start(vec![PathBuf::from("/nonexistent/a.txt")]);
        let mut receiver = ReceivingEnd::start();
        let outcome = session
            .run(|message, reply| {
                receiver.negotiate(&message, reply);
                assert!(
                    !matches!(message, Some(SignalingMessage::Ability(_))),
                    "the receiver was asked about files that cannot be read"
                );
            })
            .await;
        assert!(matches!(outcome, Ok(SessionOutcome::Ended)), "{outcome:?}");
        assert!(matches!(session.control.file_send(), FileSend::NotSent(_)));

        // Cancel on the card before the link is up: nothing is asked, and
        // the files do not go once it is.
        let (_source, paths, _) = files_to_send();
        let mut session = FilesSession::start(paths);
        let control = session.control.clone();
        let outcome = session
            .run(|message, _reply| {
                assert!(!matches!(message, Some(SignalingMessage::Ability(_))));
                control.cancel_files();
            })
            .await;
        assert!(matches!(outcome, Ok(SessionOutcome::Ended)), "{outcome:?}");
        assert_eq!(
            session.control.file_send(),
            FileSend::NotSent("Cancelled.".into())
        );
        session.control.release_queued_files();
        assert_eq!(session.control.take_file_request(), None);
    }

    /// The receiver's user pressed Disconnect, or Stop was pressed on this
    /// card: the session ends either way, and is not taken for a finished
    /// transfer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_files_only_session_cut_short_does_not_look_finished() {
        let (_source, paths, _) = files_to_send();
        let mut session = FilesSession::start(paths);
        let outcome = session
            .run(|message, reply| {
                if let Some(SignalingMessage::SdpOffer { .. }) = message {
                    let reason = SessionEndReason::UserStopped;
                    reply
                        .try_send(SignalingMessage::SessionEnd { reason })
                        .unwrap();
                }
            })
            .await;
        // `Lost`, which `only_once` makes the end of a files-only session.
        let Ok(SessionOutcome::Lost(reason)) = outcome else {
            panic!("{outcome:?}");
        };
        assert!(reason.contains("before the files were sent"), "{reason}");

        let (_source, paths, _) = files_to_send();
        let mut session = FilesSession::start(paths);
        let control = session.control.clone();
        let outcome = session.run(|_message, _reply| control.stop()).await;
        let error = outcome.expect_err("Stop is an end");
        assert!(error.to_string().contains("stopped by user"));
    }
}
