//! The two gates in front of the screen: Allow, then the code (or the proof
//! of a remembered sender). See the module docs in `mod.rs`.
//!
//! Security-relevant: every path to `admit` must pass both gates.

use super::*;

impl SessionLoop {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_session_request(
        &mut self,
        connection: ConnectionId,
        peer: SocketAddr,
        via_relay: bool,
        reply: ConnectionHandle,
        display_name: String,
        protocol_version: u32,
        capabilities: Capabilities,
        sender_id: String,
        paired: bool,
        files_only: bool,
    ) {
        if protocol_version != PROTOCOL_VERSION {
            warn!(
                sender = %display_name,
                theirs = protocol_version,
                ours = PROTOCOL_VERSION,
                "Rejecting session: protocol version mismatch"
            );
            // For the window's note. A poisoned lock only loses the note.
            if let Ok(mut at) = self.version_refused.lock() {
                *at = Some(std::time::Instant::now());
            }
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::VersionMismatch,
                wait_secs: None,
            });
            return;
        }

        if files_only {
            // No picture and no sound, so no codec is needed. The files go
            // over data channels, and those need the SCTP elements here.
            // Never through a relay: a Reach ID is given out for a cast.
            if via_relay || !openplay_pipeline::data_channels_available() {
                warn!(sender = %display_name, "Rejecting a files-only session: it came through a relay, or there are no SCTP elements");
                reply.send(SignalingMessage::SessionReject {
                    reason: RejectReason::NoCompatibleCodecs,
                    wait_secs: None,
                });
                return;
            }
        } else if !capabilities.video_codecs.iter().any(|c| c == "h264") {
            warn!(sender = %display_name, "Rejecting session: no H.264 support");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::NoCompatibleCodecs,
                wait_secs: None,
            });
            return;
        }

        if self.owns_session(connection) {
            debug!(%connection, "Ignoring a request from a sender already on screen");
            return;
        }

        // A second request on a connection which already has a prompt (or a code)
        // must not change it. Else the name could change under the user's click.
        // The first request's data stays.
        if self.pending.contains_key(&connection) {
            debug!(%connection, "Ignoring a repeated request; the first one is pending");
            return;
        }

        // One prompt for each connection. Else a sender could withdraw its request and
        // ask again, with another name, till somebody presses Deny.
        if self.prompted.contains_key(&connection) {
            debug!(%connection, "Refusing a second request on one connection");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            });
            reply.close();
            return;
        }

        // A pipe which the relay handed over just before Reach was turned off.
        if via_relay && !self.reach.is_on() {
            info!(%connection, "Refusing a request through the relay: Reach is off");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            });
            reply.close();
            return;
        }

        // A source which was just refused gets no prompt, so it cannot make the
        // Allow dialog appear again and again. This only refuses, never accepts.
        //
        // The reply says how long is left, to the address that has to wait and
        // about its own wait only, so that its person is not left guessing.
        if let Some(wait_secs) = self.cooldown_left(peer.ip()) {
            info!(%peer, wait_secs, "Turning a request away: this source was refused a moment ago");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: Some(wait_secs),
            });
            reply.close();
            return;
        }

        // Only so many fit on the screen. Whoever comes after that is refused,
        // nobody already on screen gets replaced.
        if self.active.len() >= self.config.max_screens as usize {
            warn!(sender = %display_name, "Rejecting session: the screen is full");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            });
            return;
        }

        // A prompt on screen is as exclusive as an active session.
        //
        // The prompt names the sender, and the person deciding has only that name to
        // go by. If we accept a second request now, both the name and the connection
        // id held by the window get overwritten. A sender coming in between reading
        // the prompt and pressing Allow would then get that approval. It can even do
        // this on purpose by sending requests till a click happens. So we refuse. If
        // the first sender goes away, its prompt is removed within one liveness tick,
        // so the receiver cannot get stuck.
        // (A request on a connection which has its own prompt was dropped above, so
        // any prompt found here belongs to someone else.)
        if let Some(existing) = self.pending.values().next() {
            warn!(
                sender = %display_name,
                waiting_on = %existing.display_name,
                "Rejecting session: a consent prompt is already on screen"
            );
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            });
            return;
        }

        let framerate = capabilities
            .max_framerate
            .unwrap_or(self.config.framerate)
            .min(self.config.framerate);

        info!(
            sender = %display_name,
            %peer,
            %connection,
            framerate,
            "Session requested — waiting for the user to approve it"
        );

        // An Apple device's prompt, code or cast has the screen. Checked and
        // raised under the status lock, which the Apple side also takes
        // first (`crate::airplay_rx`), so the two prompts are never both up.
        let raised = {
            let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
            let free = !self.apple.busy();
            if free {
                *status = Status::PendingConsent {
                    sender_name: display_name.clone(),
                    connection,
                    via_relay,
                    files_only,
                };
            }
            free
        };
        if !raised {
            warn!(sender = %display_name, "Rejecting session: an Apple device has the screen");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            });
            return;
        }
        self.prompted.insert(connection, reply.clone());

        self.pending.insert(
            connection,
            Pending {
                reply,
                peer_ip: peer.ip(),
                via_relay,
                display_name,
                framerate,
                audio: capabilities.audio_codecs.iter().any(|c| c == "opus"),
                sender_id,
                paired,
                files_only,
                remember: false,
                stage: Stage::Consent,
            },
        );
    }

    /// Applies the user's Allow or Deny to a pending request.
    pub(super) fn handle_decision(&mut self, decision: Decision) {
        let connection = decision.connection;
        let Some(pending) = self.pending.get_mut(&connection) else {
            debug!(%connection, "Consent answer for a request that is no longer pending");
            return;
        };

        if !decision.accept {
            info!(sender = %pending.display_name, "{}", denied_words(pending.files_only));
            self.reject(connection, RejectReason::Denied);
            return;
        }
        if !matches!(pending.stage, Stage::Consent) {
            debug!(%connection, "Already approved");
            return;
        }
        // Reach was turned off while the prompt was up; `Command::ReachOff` may not
        // have come yet.
        if pending.via_relay && !self.reach.is_on() {
            info!(%connection, "Reach is off: refusing the request from the relay");
            self.reject(connection, RejectReason::Denied);
            return;
        }
        // Over a relay nothing is remembered and nothing remembered is used, whatever
        // the sender or the window says. A copy of a remembered secret plus a Reach ID
        // must not skip the code.
        pending.remember = decision.remember && !pending.via_relay;

        let remembered = (pending.paired && !pending.via_relay)
            .then(|| self.security.paired.secret(&pending.sender_id))
            .flatten();
        if let Some(secret) = remembered {
            info!(sender = %pending.display_name, "Approved; checking the remembered device");
            let nonce = pairing::random_hex();
            pending.reply.send(SignalingMessage::AuthChallenge {
                nonce: nonce.clone(),
            });
            pending.stage = Stage::Remembered { secret, nonce };
            // Prompt is answered. Nothing more to show till the proof comes,
            // but the sender is still on its way in: the Apple side must
            // know before the status says `Waiting`.
            self.sync_pending();
            set_status(&self.status, idle_status(self.undiscoverable.as_deref()));
            return;
        }

        info!(sender = %pending.display_name, "Approved; showing a code");
        let code = pairing::generate_code();
        let (exchange, message) =
            CodeExchange::start(Side::Receiver, &code, &self.security.fingerprint);
        pending.reply.send(SignalingMessage::PairingChallenge {
            receiver_pub_ecdh: message,
        });
        set_status(
            &self.status,
            Status::ShowingCode {
                sender_name: pending.display_name.clone(),
                code: code.clone(),
                connection,
                via_relay: pending.via_relay,
            },
        );
        pending.stage = Stage::Code(exchange);
    }

    /// Checks the code answer from the sender. Only one try is given. A wrong code
    /// ends the request, so each guess needs Allow to be pressed again.
    pub(super) fn handle_code_answer(
        &mut self,
        connection: ConnectionId,
        message: &str,
        proof: &str,
    ) {
        // Look at the stage before touching it. Taking it first turned a stray
        // answer into a downgrade of a remembered sender to `Consent`, which left
        // a prompt nobody could see and blocked everyone else with `Busy`.
        if !matches!(
            self.pending.get(&connection).map(|p| &p.stage),
            Some(Stage::Code(_))
        ) {
            warn!(%connection, "Ignoring a code answer that was not asked for");
            return;
        }
        let Some(mut pending) = self.pending.remove(&connection) else {
            return;
        };
        let Stage::Code(exchange) = std::mem::replace(&mut pending.stage, Stage::Consent) else {
            return;
        };

        let key = exchange
            .finish(message)
            .ok()
            .filter(|key| key.verify(Side::Sender, proof));
        let Some(key) = key else {
            warn!(sender = %pending.display_name, "Wrong code");
            self.pending.insert(connection, pending);
            self.reject(connection, RejectReason::WrongCode);
            return;
        };

        // As in `handle_decision`: the right code is no reason to let in a sender from
        // the relay once Reach is off.
        if pending.via_relay && !self.reach.is_on() {
            info!(%connection, "Reach is off: refusing the request from the relay");
            self.pending.insert(connection, pending);
            self.reject(connection, RejectReason::Denied);
            return;
        }

        pending.reply.send(SignalingMessage::PairingConfirm {
            confirm: key.proof(Side::Receiver),
            receiver_cert_fingerprint: self.security.fingerprint.clone(),
        });
        if pending.remember {
            // The sender picks its own id, so a sender must never replace a saved
            // entry: one that claimed another device's id could otherwise make
            // that device pair again. A sender that really lost its secret is
            // asked for the code each time until "Forget remembered devices".
            if self.security.paired.secret(&pending.sender_id).is_some() {
                warn!(
                    sender = %pending.display_name,
                    "A device with this id is already remembered; keeping the saved one"
                );
            } else if let Err(e) = self
                .security
                .paired
                .remember(&pending.sender_id, &key.remembered_secret())
            {
                warn!("Could not remember this sender: {e}");
            }
        }
        self.admit(connection, pending);
    }

    /// Checks the proof of a remembered sender and sends back our proof.
    pub(super) fn handle_remembered_answer(
        &mut self,
        connection: ConnectionId,
        sender_nonce: &str,
        proof: &str,
    ) {
        let Some(pending) = self.pending.remove(&connection) else {
            return;
        };
        let Stage::Remembered { secret, nonce } = &pending.stage else {
            warn!(%connection, "Ignoring an authentication answer that was not asked for");
            self.pending.insert(connection, pending);
            return;
        };

        let fingerprint = &self.security.fingerprint;
        if !pairing::verify_auth_proof(
            secret,
            Side::Sender,
            nonce,
            sender_nonce,
            fingerprint,
            proof,
        ) {
            warn!(sender = %pending.display_name, "Remembered secret did not match");
            self.pending.insert(connection, pending);
            self.reject(connection, RejectReason::NotPaired);
            return;
        }

        pending.reply.send(SignalingMessage::AuthConfirm {
            proof: pairing::auth_proof(secret, Side::Receiver, nonce, sender_nonce, fingerprint),
        });
        self.admit(connection, pending);
    }

    /// Refuses a pending request and removes the prompt.
    ///
    /// The connection is closed after the refusal and its source waits a while
    /// before it can ask again. Without both, a peer could send the next request
    /// at once and keep the Allow dialog on the screen.
    pub(super) fn reject(&mut self, connection: ConnectionId, reason: RejectReason) {
        if let Some(pending) = self.pending.remove(&connection) {
            pending.reply.send(SignalingMessage::SessionReject {
                reason,
                wait_secs: None,
            });
            pending.reply.close();
            // A relayed sender's address is its own and never comes back. The wait
            // before the next Reach ID does this job (`reach.rs`).
            if !pending.via_relay {
                self.start_cooldown(pending.peer_ip);
            }
        }
        self.reset_status();
    }

    /// Reach was turned off: a request which came through the relay is refused.
    pub(super) fn reach_turned_off(&mut self) {
        let relayed: Vec<ConnectionId> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.via_relay)
            .map(|(connection, _)| *connection)
            .collect();
        for connection in relayed {
            info!(%connection, "Reach is off: taking away its prompt");
            self.reject(connection, RejectReason::Denied);
        }
    }

    /// The whole seconds, rounded up, that `ip` still has to wait after a
    /// refusal. `None` when it does not have to wait.
    pub(super) fn cooldown_left(&self, ip: IpAddr) -> Option<u32> {
        let left = self
            .cooldowns
            .get(&ip)?
            .until
            .checked_duration_since(std::time::Instant::now())
            .filter(|left| !left.is_zero())?;
        let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        Some(u32::try_from(secs).unwrap_or(MAX_WAIT_SECS))
    }

    /// 10 s after a refusal, doubling on each repeat up to 2 minutes. An entry is
    /// forgotten after 10 minutes without a refusal. The table is capped, and a full
    /// table drops the entry which expires first (that only lifts a refusal).
    pub(super) fn start_cooldown(&mut self, ip: IpAddr) {
        use std::time::{Duration, Instant};
        const FIRST: Duration = Duration::from_secs(10);
        const MAX: Duration = Duration::from_secs(MAX_WAIT_SECS as u64);
        const FORGET_AFTER: Duration = Duration::from_secs(600);
        const MAX_ENTRIES: usize = 64;

        let now = Instant::now();
        self.cooldowns
            .retain(|_, c| now.duration_since(c.last) < FORGET_AFTER);
        if self.cooldowns.len() >= MAX_ENTRIES && !self.cooldowns.contains_key(&ip) {
            if let Some(oldest) = self
                .cooldowns
                .iter()
                .min_by_key(|(_, c)| c.until)
                .map(|(ip, _)| *ip)
            {
                self.cooldowns.remove(&oldest);
            }
        }
        let delay = self
            .cooldowns
            .get(&ip)
            .map_or(FIRST, |c| (c.delay * 2).min(MAX));
        self.cooldowns.insert(
            ip,
            Cooldown {
                until: now + delay,
                delay,
                last: now,
            },
        );
    }

    /// Starts the session once the sender has crossed both gates.
    pub(super) fn admit(&mut self, connection: ConnectionId, pending: Pending) {
        pending.reply.send(SignalingMessage::SessionAccept {
            receiver_id: self.config.display_name.clone(),
            negotiated: NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: pending.audio.then(|| "opus".to_string()),
                max_bitrate_kbps: self.config.max_bitrate_kbps,
                framerate: pending.framerate,
                screen: None,
            },
            data_channels: openplay_pipeline::data_channels_available(),
        });

        self.active.push(Active {
            connection,
            reply: pending.reply,
            display_name: pending.display_name,
            media: None,
            frame: SharedFrame::default(),
            connected: false,
            via_relay: pending.via_relay,
            files_only: pending.files_only,
            direct_by: None,
            disconnected_since: None,
        });
        self.reset_status();
        self.publish();
    }
}

/// The log line for a request the person refused. A request for files only
/// is not a cast, and is not called one.
pub(super) fn denied_words(files_only: bool) -> &'static str {
    if files_only {
        "User refused the request to send files"
    } else {
        "User denied the cast"
    }
}
