//! The session loop: signaling messages, the media session and teardown.
//! The two gates a sender crosses first are in `gate.rs`.

use super::*;

use openplay_abilities::clipboard::CLIPBOARD_CHANNEL_LABEL;
use openplay_abilities::quick_send::FILES_CHANNEL_LABEL;
use openplay_pipeline::{
    accept_data_channels, data_channels_available, AdaptReason, BitrateController,
    BASE_CHANNEL_LABEL,
};
use openplay_protocol::BitrateHintReason;
use std::sync::atomic::Ordering;

impl SessionLoop {
    pub(super) fn new(
        config: AppConfig,
        status: SharedStatus,
        undiscoverable: Option<String>,
        security: Security,
    ) -> Self {
        let files_paired = security.paired.clone();
        let (channels_tx, channels_rx) = mpsc::unbounded_channel();
        let files = files::FilesHub::new(files_paired, openplay_common::downloads_dir());
        let phone = abilities::PhoneHub::new(Arc::clone(&files.rules), Default::default());
        Self {
            config,
            status,
            pending: HashMap::new(),
            active: Vec::new(),
            undiscoverable,
            security,
            tiles: SharedTiles::default(),
            cooldowns: HashMap::new(),
            prompted: HashMap::new(),
            files,
            phone,
            reach: Default::default(),
            clipboard: clipboard::ClipboardHub::default(),
            channels_tx,
            channels_rx: Some(channels_rx),
            apple: Default::default(),
            has_pending: Default::default(),
            version_refused: Default::default(),
        }
    }

    pub(super) async fn run(
        mut self,
        mut incoming: mpsc::Receiver<IncomingMessage>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        // GStreamer threads send WebRTC events on this channel. We pass them on to
        // the connection which owns the current session.
        let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel::<SessionEvent>();

        // The transport tells us about a dropped connection only by closing the reply
        // channel. Without this check, a sender which loses power would show as
        // connected forever.
        // Data channels opened by an approved sender arrive here.
        let (_unused_tx, unused_rx) = mpsc::unbounded_channel();
        let mut channels = self.channels_rx.take().unwrap_or(unused_rx);

        let mut liveness = tokio::time::interval(std::time::Duration::from_secs(2));
        liveness.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                Some(incoming) = incoming.recv() => {
                    self.handle_message(incoming, &webrtc_tx);
                    // A cast question that just came up pauses touch control.
                    self.sync_phone();
                }
                Some(command) = commands.recv() => match command {
                    Command::Decide(decision) => self.handle_decision(decision),
                    Command::Disconnect(connection) => {
                        self.tear_down(connection, SessionEndReason::UserStopped);
                    }
                    Command::FilesDecide {
                        connection,
                        prompt,
                        allow,
                    } => self.handle_files_decision(connection, prompt, allow),
                    Command::Transfer(connection, command) => {
                        self.handle_transfer_command(connection, command);
                    }
                    Command::FilesStop(connection) => self.stop_files_and_tell(connection),
                    Command::ReachOff => self.reach_turned_off(),
                    Command::ClipboardDecide {
                        connection,
                        prompt,
                        allow,
                    } => self.handle_clipboard_decision(connection, prompt, allow),
                    Command::ClipboardSend(connection, text) => {
                        self.handle_clipboard_send(connection, text.0);
                    }
                    Command::ClipboardStop(connection) => {
                        self.stop_clipboard_and_tell(connection);
                    }
                    Command::PhoneDecide {
                        connection,
                        prompt,
                        ability,
                        allow,
                    } => self.handle_phone_decision(connection, prompt, ability, allow),
                    Command::PhoneStop(connection, ability) => {
                        self.stop_phone_ability(connection, ability);
                    }
                    Command::InputDrawn(connection) => self.phone.input.drawn(connection),
                    Command::NoticesShow(connection, show) => {
                        self.phone.notices.set_show(connection, show);
                    }
                    Command::LinkAnswer {
                        connection,
                        link,
                        open,
                    } => self.phone.link.answer(connection, link, open),
                    Command::LinkSend(connection, link) => self.phone.link.send(connection, link),
                },
                Some((connection, opened)) = channels.recv() => {
                    self.handle_channel(connection, opened);
                }
                Some((connection, event)) = webrtc_rx.recv() => {
                    self.handle_webrtc_event(connection, event);
                }
                _ = liveness.tick() => {
                    self.sync_phone();
                    self.drop_dead_connections();
                    self.adapt_bitrate().await;
                }
                else => break,
            }
            self.sync_pending();
        }

        debug!("Signaling message loop ended");
    }

    /// Handles one signaling message.
    pub(super) fn handle_message(
        &mut self,
        incoming: IncomingMessage,
        webrtc_tx: &mpsc::UnboundedSender<SessionEvent>,
    ) {
        let IncomingMessage {
            message,
            reply,
            connection,
            peer,
            via_feed,
        } = incoming;

        match message {
            SignalingMessage::SessionRequest {
                display_name,
                protocol_version,
                capabilities,
                sender_id,
                paired,
                files_only,
            } => self.handle_session_request(
                connection,
                peer,
                via_feed,
                reply,
                display_name,
                protocol_version,
                capabilities,
                sender_id,
                paired,
                files_only,
            ),

            SignalingMessage::PairingResponse {
                sender_pub_ecdh,
                pin_proof,
            } => self.handle_code_answer(connection, &sender_pub_ecdh, &pin_proof),

            SignalingMessage::AuthResponse { nonce, proof } => {
                self.handle_remembered_answer(connection, &nonce, &proof);
            }

            SignalingMessage::SdpOffer { sdp } => {
                self.handle_offer(connection, &sdp, webrtc_tx);
            }

            SignalingMessage::IceCandidate {
                candidate,
                sdp_mline_index,
                ..
            } => {
                let Some(media) = self.media_for(connection) else {
                    debug!(%connection, "Ignoring ICE for a connection with no session");
                    return;
                };
                media
                    .peer
                    .add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
            }

            SignalingMessage::IceComplete => {
                debug!(%connection, "Sender finished gathering ICE candidates");
            }

            SignalingMessage::Ping { timestamp_ms } => {
                reply.send(SignalingMessage::Pong {
                    timestamp_ms,
                    // Send our own clock reading, do not echo. If we echo the sender's
                    // value, every clock offset comes out as exactly -rtt/2. It looks
                    // believable but is always wrong, and no test would catch it.
                    receiver_timestamp_ms: now_millis(),
                });
            }

            SignalingMessage::SessionEnd { reason } => {
                // Only the owner of the session can end it. Else any peer on the
                // network could stop someone's cast.
                if self.owns_session(connection) {
                    info!(?reason, %connection, "Sender ended the session");
                    self.tear_down(connection, SessionEndReason::UserStopped);
                } else if !self.pending.contains_key(&connection) {
                    warn!(%connection, "Ignoring SessionEnd from a non-owning connection");
                }
                // Gone, as after a refusal. Else the connection could ask again at once.
                if let Some(pending) = self.pending.remove(&connection) {
                    pending.reply.close();
                    self.reset_status();
                }
            }

            // Quick Send is the one ability wired to the network (`files.rs`).
            // An approved sender that asks for any other gets a clear
            // "unsupported". Anyone else gets nothing: an ability needs a
            // session first, and a stranger must not learn what this build does.
            SignalingMessage::Ability(ability) => {
                self.handle_ability(connection, &reply, ability);
            }

            other => {
                debug!(msg = ?std::mem::discriminant(&other), "Unhandled signaling message");
            }
        }
    }

    /// Builds the media pipeline and answers the offer.
    pub(super) fn handle_offer(
        &mut self,
        connection: ConnectionId,
        sdp: &str,
        webrtc_tx: &mpsc::UnboundedSender<SessionEvent>,
    ) {
        let Some(index) = self.active.iter().position(|a| a.connection == connection) else {
            warn!(%connection, "Ignoring an SDP offer with no approved session");
            return;
        };
        let active = &self.active[index];
        if active.media.is_some() {
            warn!(%connection, "Ignoring a second SDP offer — renegotiation is not supported");
            return;
        }
        // We said so in SessionAccept. A sender that offers data anyway would
        // get a session that connects and shows nothing; end it with a reason.
        if offer_has_data(sdp) && !data_channels_available() {
            error!(%connection, "The offer has a data section, and this machine has no SCTP elements");
            self.fail(
                connection,
                "The sender needs data channels, which this receiver cannot carry \
                 (the GStreamer SCTP plugin is missing)",
            );
            return;
        }

        // The person was asked about files, so files is all this session may
        // carry. A picture or sound in its offer ends it; it cannot become a
        // cast without a new request and a new Allow.
        let files_only = active.files_only;
        if files_only && (offer_has_other_than_data(sdp) || !offer_has_data(sdp)) {
            error!(%connection, "A files-only session offered something other than data channels");
            self.fail(
                connection,
                "This connection was approved for sending files only",
            );
            return;
        }
        let could_not_start = if files_only {
            "Could not start the connection"
        } else {
            "Could not start video"
        };

        let frame_slot = Arc::clone(&active.frame);
        // A files-only session gets a pipeline that plays and shows nothing,
        // whatever its offer turns out to carry. The check above reads the
        // offer as text; this does not depend on how it was read.
        let built = if files_only {
            ReceiverPipeline::data_only()
        } else {
            ReceiverPipeline::with_frame_handler(Arc::new(move |frame| {
                store_frame(&frame_slot, frame);
            }))
        };
        let pipeline = match built {
            Ok(p) => p,
            Err(e) => {
                error!("Failed to build the receiver pipeline: {e:#}");
                self.fail(connection, &format!("{could_not_start}: {e}"));
                return;
            }
        };

        // Each session has its own channel, and we tag its events with the
        // connection before they reach the session loop.
        let (events_tx, mut events_rx) = mpsc::unbounded_channel::<WebRtcEvent>();

        // A pipeline error or end-of-stream (a decoder that died) arrives as a
        // Failed event, so the tile ends instead of freezing on the last frame.
        if let Err(e) = pipeline.setup_bus_watch(bus_handler_with_events(events_tx.clone())) {
            warn!("Could not watch the receiver pipeline bus: {e:#}");
        }
        let tagged = webrtc_tx.clone();
        tokio::spawn(async move {
            while let Some(event) = events_rx.recv().await {
                if tagged.send((connection, event)).is_err() {
                    break;
                }
            }
        });
        let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Answerer, events_tx);
        let via_relay = active.via_relay;
        if let Some(stun) = self.reach.stun_for(via_relay) {
            peer.set_stun_server(&stun);
        }

        // Data channels: keep the sender's base channel, and its `files` or
        // `clipboard` channel only while a person's yes to that stands. Every
        // other channel is closed; without this rule webrtcbin would leave
        // any channel the sender opens open.
        let files_allowed = self.files_allowed_flag(connection);
        let clipboard_allowed = self.clipboard_allowed_flag(connection);
        let phone_allowed = self.phone_flags(connection);
        let (channels_tx, mut channels_rx) = mpsc::unbounded_channel();
        accept_data_channels(
            pipeline.webrtcbin(),
            move |label| {
                label == BASE_CHANNEL_LABEL
                    || (label == FILES_CHANNEL_LABEL && files_allowed.load(Ordering::SeqCst))
                    || (label == CLIPBOARD_CHANNEL_LABEL
                        && clipboard_allowed.load(Ordering::SeqCst))
                    || phone_allowed.allows(label)
            },
            channels_tx,
        );
        let tagged_channels = self.channels_tx.clone();
        tokio::spawn(async move {
            while let Some(opened) = channels_rx.recv().await {
                if tagged_channels.send((connection, opened)).is_err() {
                    break;
                }
            }
        });

        // Pipeline must be playing before we create the answer. Else webrtcbin has
        // no clock and gives no ICE candidates.
        if let Err(e) = pipeline.start() {
            error!("Failed to start the receiver pipeline: {e:#}");
            self.fail(connection, &format!("{could_not_start}: {e}"));
            return;
        }

        if let Err(e) = peer.set_remote_description(SdpKind::Offer, sdp) {
            error!("Failed to apply the sender's offer: {e:#}");
            self.fail(
                connection,
                &format!(
                    "Could not accept the {} offer: {e}",
                    if files_only { "connection" } else { "video" }
                ),
            );
            return;
        }

        info!(%connection, "SDP offer accepted — answering");
        // We offered `max_bitrate_kbps` in SessionAccept, so it is the ceiling.
        let bitrate = BitrateController::new(self.config.max_bitrate_kbps);
        self.active[index].media = Some(Media {
            pipeline,
            peer,
            bitrate,
            audio_only: !offer_has_video(sdp),
        });
        self.active[index].direct_by =
            via_relay.then(|| std::time::Instant::now() + reach::DIRECT_LIMIT);
        self.publish();
    }

    /// Sends a WebRTC event to the sender, or shows it in the UI.
    pub(super) fn handle_webrtc_event(&mut self, connection: ConnectionId, event: WebRtcEvent) {
        let Some(active) = self.active.iter_mut().find(|a| a.connection == connection) else {
            debug!("Dropping a WebRTC event with no active session");
            return;
        };

        match event {
            WebRtcEvent::LocalDescription { kind, sdp } => {
                if kind != SdpKind::Answer {
                    warn!(
                        ?kind,
                        "Receiver produced a description that is not an answer"
                    );
                    return;
                }
                active.reply.send(SignalingMessage::SdpAnswer { sdp });
            }
            WebRtcEvent::IceCandidate {
                sdp_mline_index,
                candidate,
            } => {
                active.reply.send(SignalingMessage::IceCandidate {
                    candidate,
                    sdp_mid: None,
                    sdp_mline_index: Some(sdp_mline_index),
                });
            }
            WebRtcEvent::IceGatheringComplete => {
                active.reply.send(SignalingMessage::IceComplete);
            }
            WebRtcEvent::Connected => {
                info!(sender = %active.display_name, "Media session connected");
                active.connected = true;
                active.disconnected_since = None;
                active.direct_by = None;
                self.publish();
            }
            WebRtcEvent::Disconnected => {
                // Often a short Wi-Fi blip. Wait for it to come back; the liveness
                // tick ends the tile if it does not (see `LINK_GRACE`).
                info!("Media session disconnected — waiting to see if it recovers");
                active.connected = false;
                active
                    .disconnected_since
                    .get_or_insert_with(std::time::Instant::now);
                self.publish();
            }
            WebRtcEvent::Failed(reason) => {
                error!(%reason, "Media session failed");
                if active.direct_by.is_some() && reach::no_way_found(&reason) {
                    self.fail(connection, reach::NO_DIRECT);
                    return;
                }
                self.fail_with(connection, &reason, SessionEndReason::NetworkLost);
            }
        }
    }

    /// Reads each connected session's network stats and, when the controller
    /// says so, tells that sender a new bitrate. Runs on the 2-second tick.
    pub(super) async fn adapt_bitrate(&mut self) {
        for active in self.active.iter_mut().filter(|a| a.connected) {
            let Some(media) = active.media.as_mut() else {
                continue;
            };
            let Some(sample) = media.pipeline.network_sample().await else {
                continue;
            };
            let Some(target) = media.bitrate.update(sample) else {
                continue;
            };
            let reason = match target.reason {
                AdaptReason::PacketLoss => BitrateHintReason::PacketLoss,
                // Jitter is the delay signal a receiver can measure on its own.
                AdaptReason::HighJitter => BitrateHintReason::HighRtt,
                AdaptReason::Recovery => BitrateHintReason::Recovery,
            };
            info!(
                sender = %active.display_name,
                kbps = target.kbps,
                ?reason,
                "Asking for a new bitrate"
            );
            active.reply.send(SignalingMessage::BitrateHint {
                target_kbps: target.kbps,
                reason,
            });
        }
    }

    /// Ends sessions and prompts of senders which have gone away.
    pub(super) fn drop_dead_connections(&mut self) {
        self.prompted.retain(|_, reply| reply.is_connected());
        let waiting = self.pending.len();
        self.pending.retain(|connection, pending| {
            let alive = pending.reply.is_connected();
            if !alive {
                info!(%connection, sender = %pending.display_name, "Pending sender disconnected");
            }
            alive
        });

        // If the sender has gone, its prompt, code or check must be removed from
        // the screen. Else the user would approve a device which is not there.
        if self.pending.len() < waiting {
            self.reset_status();
        }

        let gone: Vec<ConnectionId> = self
            .active
            .iter()
            .filter(|a| !a.reply.is_connected())
            .map(|a| a.connection)
            .collect();
        for connection in gone {
            info!(%connection, "Sender disconnected — ending the session");
            self.tear_down(connection, SessionEndReason::NetworkLost);
        }

        // A media link which dropped and did not come back within the grace time.
        let stale: Vec<ConnectionId> = self
            .active
            .iter()
            .filter(|a| {
                a.disconnected_since
                    .is_some_and(|at| at.elapsed() >= LINK_GRACE)
            })
            .map(|a| a.connection)
            .collect();
        for connection in stale {
            info!(%connection, "Media link did not recover — ending the session");
            self.tear_down(connection, SessionEndReason::NetworkLost);
        }

        // ICE does not always say that it found no way, it can also try for ever.
        let now = std::time::Instant::now();
        let unreachable: Vec<ConnectionId> = self
            .active
            .iter()
            .filter(|a| a.direct_by.is_some_and(|by| now >= by))
            .map(|a| a.connection)
            .collect();
        for connection in unreachable {
            info!(%connection, "No direct way to a sender which came through a relay");
            self.fail(connection, reach::NO_DIRECT);
        }
    }

    /// Media of `connection`, only if it has a session.
    pub(super) fn media_for(&self, connection: ConnectionId) -> Option<&Media> {
        self.active
            .iter()
            .find(|a| a.connection == connection)?
            .media
            .as_ref()
    }

    pub(super) fn owns_session(&self, connection: ConnectionId) -> bool {
        self.active.iter().any(|a| a.connection == connection)
    }

    /// Takes one session off the screen. The others carry on.
    ///
    /// `reason` is sent to the sender and it acts on it. After a lost network it
    /// reconnects, after a deliberate stop it does not.
    pub(super) fn tear_down(&mut self, connection: ConnectionId, reason: SessionEndReason) {
        let Some(index) = self.active.iter().position(|a| a.connection == connection) else {
            return;
        };
        let active = self.active.remove(index);
        // Its files grant, its question and its transfer end with it.
        self.end_files(connection);
        self.end_clipboard(connection);
        self.end_phone(connection);
        if let Some(media) = &active.media {
            if let Err(e) = media.pipeline.stop() {
                warn!("Failed to stop the receiver pipeline: {e:#}");
            }
        }
        active.reply.send(SignalingMessage::SessionEnd { reason });
        // The session is over. Close the socket, else the peer keeps its connection
        // slot just by answering pings.
        active.reply.close();
        self.publish();
        self.reset_status();
    }

    /// Ends one session for a fault which will only repeat on retry.
    pub(super) fn fail(&mut self, connection: ConnectionId, reason: &str) {
        self.fail_with(connection, reason, SessionEndReason::Error);
    }

    /// Ends one session and shows the reason.
    pub(super) fn fail_with(
        &mut self,
        connection: ConnectionId,
        reason: &str,
        end_reason: SessionEndReason,
    ) {
        self.tear_down(connection, end_reason);
        if self.pending.is_empty() {
            set_status(
                &self.status,
                Status::Failed {
                    reason: reason.to_string(),
                },
            );
        }
    }

    /// Tells the window who is on screen.
    pub(super) fn publish(&self) {
        let relayed = self.active.iter().filter(|a| a.via_relay);
        self.reach
            .set_casts(relayed.map(|a| a.connection).collect());
        let tiles = self
            .active
            .iter()
            .map(|a| Tile {
                id: a.connection,
                sender_name: a.display_name.clone(),
                connected: a.connected,
                frame: Arc::clone(&a.frame),
                counters: a.media.as_ref().map(|m| m.pipeline.counters()),
                audio_only: a.media.as_ref().is_some_and(|m| m.audio_only),
                // A files-only session has no sound to turn down.
                audio: (!a.files_only)
                    .then(|| a.media.as_ref().map(|m| m.pipeline.audio_control()))
                    .flatten(),
                files_only: a.files_only,
            })
            .collect();
        if let Ok(mut shared) = self.tiles.lock() {
            *shared = tiles;
        }
    }

    /// Tells the Apple side whether a sender is in `pending`. Set before the
    /// status goes back to `Waiting` with a sender still pending (a
    /// remembered one waiting for its proof), and after every message, so
    /// after `admit` it goes false only once the tile is published.
    pub(super) fn sync_pending(&self) {
        self.has_pending.store(
            !self.pending.is_empty(),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    /// Goes back to `Waiting`, but keeps the startup failure if there was one.
    ///
    /// Does nothing while a prompt or a code is on screen. One sender leaving
    /// must not wipe the question being asked about another.
    pub(super) fn reset_status(&self) {
        if self.pending.is_empty() {
            set_status(&self.status, idle_status(self.undiscoverable.as_deref()));
        }
    }
}

/// Whether the offer has a live data channel section.
///
/// Port 0 alone does not mean "rejected" here. With bundling, every section
/// after the first is written `m=application 0 ...` plus `a=bundle-only`, and
/// that is how `webrtcbin` writes the data section of a real cast.
pub(super) fn offer_has_data(sdp: &str) -> bool {
    let mut in_data_section = false;
    for line in sdp.lines().map(str::trim) {
        if line.starts_with("m=") {
            let mut parts = line.split_whitespace();
            let port = (parts.next() == Some("m=application"))
                .then(|| parts.next())
                .flatten();
            if port.is_some_and(|port| port != "0") {
                return true;
            }
            in_data_section = port.is_some();
        } else if in_data_section && line == "a=bundle-only" {
            return true;
        }
    }
    false
}

/// The offer names a section that is not a data section.
///
/// This is an allow-list on purpose, and the port is not looked at: with
/// bundling a live picture or sound section is written with port 0 and
/// `a=bundle-only`, so "port 0" does not mean "off". Any `m` line that is
/// not exactly an `application` one counts, whatever its case or spacing.
pub(super) fn offer_has_other_than_data(sdp: &str) -> bool {
    sdp.lines().map(str::trim_start).any(|line| {
        let Some(rest) = line.strip_prefix(['m', 'M']) else {
            return false;
        };
        let Some(section) = rest.trim_start().strip_prefix('=') else {
            return false;
        };
        section.split_whitespace().next() != Some("application")
    })
}

/// Whether an SDP offer has a video media line. A Sound Only sender offers
/// only audio, and the window then shows a sound card, not a picture.
///
/// This does not change who may connect: it is read after Allow and the code,
/// from the offer of a sender which is already let in.
pub(super) fn offer_has_video(sdp: &str) -> bool {
    sdp.lines().any(|line| {
        let mut parts = line.split_whitespace();
        // `m=video <port> ...`: port 0 is a rejected section, so no video.
        parts.next() == Some("m=video") && parts.next().is_some_and(|port| port != "0")
    })
}

#[cfg(test)]
mod tests {
    use super::{offer_has_data, offer_has_video};

    const AUDIO: &str = "v=0\r\no=- 1 0 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
        m=audio 9 UDP/TLS/RTP/SAVPF 97\r\na=rtpmap:97 OPUS/48000/2\r\n";
    const VIDEO: &str = "v=0\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n\
        a=rtpmap:96 H264/90000\r\n";

    const DATA: &str = "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=sctp-port:5000\r\n";

    #[test]
    fn a_data_section_is_seen_and_a_rejected_one_is_not() {
        assert!(!offer_has_data(AUDIO));
        assert!(!offer_has_data(VIDEO));
        assert!(!offer_has_data(""));
        assert!(offer_has_data(&format!("{VIDEO}{DATA}")));
        assert!(offer_has_data(&format!("{AUDIO}{DATA}")));
        // Rejected: port 0 and nothing else.
        assert!(!offer_has_data(&format!(
            "{VIDEO}m=application 0 UDP/DTLS/SCTP webrtc-datachannel\r\na=sctp-port:5000\r\n"
        )));
        // Bundled: port 0 with `a=bundle-only`. This is what a real offer has.
        assert!(offer_has_data(&format!(
            "{AUDIO}m=application 0 UDP/DTLS/SCTP webrtc-datachannel\r\n\
             a=setup:actpass\r\na=bundle-only\r\na=sctp-port:5000\r\n"
        )));
        // `a=bundle-only` on another section says nothing about data.
        assert!(!offer_has_data(&format!(
            "{AUDIO}m=video 0 UDP/TLS/RTP/SAVPF 96\r\na=bundle-only\r\n"
        )));
        assert!(!offer_has_data(&format!(
            "m=application 0 UDP/DTLS/SCTP webrtc-datachannel\r\n{VIDEO}a=bundle-only\r\n"
        )));
        for junk in [
            "m=application",
            "m=application\r\na=bundle-only",
            "m=applicationX 9",
            "a=m=application 9",
        ] {
            assert!(!offer_has_data(junk), "{junk:?}");
        }
    }

    #[test]
    fn an_offer_with_only_audio_has_no_video() {
        assert!(!offer_has_video(AUDIO));
        assert!(!offer_has_video(""));
    }

    #[test]
    fn video_and_audio_plus_video_offers_have_video() {
        assert!(offer_has_video(VIDEO));
        assert!(offer_has_video(&format!("{VIDEO}{AUDIO}")));
        assert!(offer_has_video(&format!("{AUDIO}{VIDEO}")));
    }

    #[test]
    fn a_rejected_video_section_with_port_zero_is_not_video() {
        let sdp = format!("{AUDIO}m=video 0 UDP/TLS/RTP/SAVPF 96\r\n");
        assert!(!offer_has_video(&sdp));
        assert!(offer_has_video(&format!(
            "{AUDIO}  m=video 9 UDP/TLS/RTP/SAVPF 96\r\n"
        )));
    }

    #[test]
    fn garbage_lines_never_panic_and_are_not_video() {
        for junk in [
            "m=video",
            "m=video ",
            "m=videoX 9 RTP",
            "m=",
            "\u{0}\u{ffff}m=video 9",
            "\r\n\r\n",
            "m=video\t0\tRTP",
        ] {
            assert!(!offer_has_video(junk), "{junk:?}");
        }
        assert!(offer_has_video("m=video\t9\tRTP"));
    }

    #[test]
    fn the_word_video_elsewhere_is_not_a_video_line() {
        let sdp = format!("{AUDIO}a=fmtp:97 note=m=video\r\n");
        assert!(!offer_has_video(&sdp));
    }
}
