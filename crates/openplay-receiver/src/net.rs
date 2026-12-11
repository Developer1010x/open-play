//! Discovery, signaling and the media session on the receive side.
//!
//! Three things start at launch and run till the process exits:
//!
//! - a [`ReceiverAdvertiser`], which publishes this receiver over mDNS so that
//!   senders browsing `_openplay._tcp.local.` can list it;
//! - a [`SignalingServer`], which accepts TLS WebSocket connections on the
//!   configured port and handles session negotiation;
//! - a message loop which, after a sender is let in, builds a
//!   [`ReceiverPipeline`] and answers its SDP offer.
//!
//! # Consent
//!
//! A sender has to cross two gates to reach this screen, in this order:
//!
//! 1. A person sitting in front of the screen approves that particular sender
//!    ([`Status::PendingConsent`], answered by [`NetHandle::decide`]). mDNS is
//!    unauthenticated and the sender chooses its own name. Without this gate any
//!    device on the network could bring up a code or put pixels on the screen.
//! 2. The sender proves that it can see this screen by sending back the code
//!    shown on it ([`Status::ShowingCode`]), or proves it did so earlier using
//!    the secret which both ends remembered. See [`openplay_crypto::pairing`].
//!
//! Neither gate has a timeout which accepts.
//!
//! There is one screen, so only one session runs at a time. A second sender is
//! refused with [`RejectReason::Busy`].

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use openplay_common::{AppConfig, PROTOCOL_VERSION};
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, Side};
use openplay_crypto::CertificateManager;
use openplay_discovery::{ReceiverAdvertiser, TxtRecord};
use openplay_pipeline::{
    log_bus_message, ReceiverPipeline, Role, SdpKind, StreamCounters, VideoFrame, WebRtcEvent,
    WebRtcPeer,
};
use openplay_protocol::{
    Capabilities, NegotiatedParams, RejectReason, SessionEndReason, SignalingMessage,
};
use openplay_signaling::{ConnectionHandle, ConnectionId, IncomingMessage, SignalingServer};
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

/// Connection state shown by the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Advertised over mDNS, no sender connected.
    Waiting,
    /// A sender has asked to cast and is waiting for the user to approve.
    PendingConsent {
        sender_name: String,
        connection: ConnectionId,
    },
    /// Approved. Waiting for the code below to be typed at the sender.
    ShowingCode {
        sender_name: String,
        code: String,
        connection: ConnectionId,
    },
    /// Sender is approved and the media session is being negotiated.
    Negotiating { sender_name: String },
    /// Video is coming in.
    Streaming { sender_name: String },
    /// Startup failed, so this receiver is not discoverable.
    Failed { reason: String },
}

/// Status shared between the async tasks (writers) and the egui window (reader).
pub type SharedStatus = Arc<Mutex<Status>>;

/// Latest decoded frame. The counter tells the window whether it has already
/// uploaded this frame.
#[derive(Default)]
pub struct FrameSlot {
    pub frame: Option<VideoFrame>,
    pub sequence: u64,
}

/// Frame slot shared with the window. A GStreamer thread writes to it.
pub type SharedFrame = Arc<Mutex<FrameSlot>>;

/// Counters of the current session, for the stats overlay.
pub type SharedCounters = Arc<Mutex<Option<Arc<StreamCounters>>>>;

/// File in the data directory which holds the remembered senders.
const PAIRED_FILE: &str = "paired-senders.json";

/// What the user answered on a [`Status::PendingConsent`] prompt.
#[derive(Debug, Clone, Copy)]
struct Decision {
    connection: ConnectionId,
    accept: bool,
    /// Next time this sender need not enter the code.
    remember: bool,
}

/// Holds everything started for the network side.
///
/// Dropping it unregisters the mDNS service (through the `Drop` of
/// `ReceiverAdvertiser`) and shuts down the runtime. So the app must keep it as
/// long as the window is open.
pub struct NetHandle {
    _runtime: tokio::runtime::Runtime,
    _advertiser: Option<ReceiverAdvertiser>,
    status: SharedStatus,
    frame: SharedFrame,
    decisions: mpsc::UnboundedSender<Decision>,
    counters: SharedCounters,
    paired: PairedStore,
}

impl NetHandle {
    /// Status cell which the window reads every frame.
    pub fn status(&self) -> SharedStatus {
        Arc::clone(&self.status)
    }

    /// Frame slot from which the window uploads.
    pub fn frame(&self) -> SharedFrame {
        Arc::clone(&self.frame)
    }

    /// Totals of the current session, if any.
    pub fn counters(&self) -> Option<Arc<StreamCounters>> {
        self.counters.lock().ok()?.clone()
    }

    /// Senders which can skip the code.
    pub fn paired(&self) -> &PairedStore {
        &self.paired
    }

    /// Answers a pending consent prompt. Refusing also cancels a code which is
    /// on screen.
    ///
    /// The connection id comes from the [`Status::PendingConsent`] which the window
    /// is showing. So the answer cannot go to a different sender which connected in
    /// between.
    pub fn decide(&self, connection: ConnectionId, accept: bool, remember: bool) {
        let decision = Decision {
            connection,
            accept,
            remember,
        };
        if self.decisions.send(decision).is_err() {
            warn!("Consent channel closed — the signaling loop is gone");
        }
    }
}

/// Starts mDNS advertisement, the signaling server and the session loop.
///
/// Failure to advertise is not fatal, because a sender which is given the
/// address by hand can still connect. So both parts report errors separately
/// and the app is not aborted.
pub fn start(config: &AppConfig) -> Result<NetHandle> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to build the tokio runtime")?;

    let data_dir = openplay_common::data_dir();
    let certs = CertificateManager::load_or_generate(&data_dir)
        .context("Failed to load or generate the TLS certificate")?;

    let status: SharedStatus = Arc::new(Mutex::new(Status::Waiting));
    let frame: SharedFrame = Arc::new(Mutex::new(FrameSlot::default()));

    // Advertise first. The fingerprint in the TXT record must match the
    // certificate which the signaling server will present.
    //
    // mDNS registration has to happen inside the runtime, because the daemon
    // spawns work which needs a reactor. That is why we `enter` it here.
    let advertiser = {
        let _guard = runtime.enter();
        match ReceiverAdvertiser::new(&txt_record(config, certs.fingerprint())) {
            Ok(adv) => Some(adv),
            Err(e) => {
                error!("mDNS advertisement failed, this receiver will not be listed: {e}");
                None
            }
        }
    };

    // If advertising fails, the receiver still works for a sender which has the
    // address. So tell the user that, instead of showing a hard error while the
    // server is about to start listening.
    let undiscoverable = advertiser.is_none().then(|| {
        "Not discoverable on this network — senders must be pointed here by address".to_string()
    });
    if let Some(reason) = &undiscoverable {
        set_status(
            &status,
            Status::Failed {
                reason: reason.clone(),
            },
        );
    }

    let tls_config = certs
        .server_config()
        .context("Failed to build the TLS server config")?;

    // Bind before reporting success. Then a port clash is shown to the user as an
    // error, and not as a log line after the window already says "listening".
    //
    // `[::]` accepts IPv4 also on dual-stack hosts. This matters because mDNS
    // advertises all interface addresses, IPv6 also. If we bind only IPv4, we
    // publish addresses on which nothing is listening. Hosts with IPv6 disabled
    // fall back to `0.0.0.0`.
    let server = runtime
        .block_on(async {
            let v6 = SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, config.port));
            match SignalingServer::bind(v6, Arc::clone(&tls_config)).await {
                Ok(server) => Ok(server),
                Err(e) => {
                    debug!("Dual-stack bind failed ({e:#}), falling back to IPv4");
                    let v4 = SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, config.port));
                    SignalingServer::bind(v4, tls_config).await
                }
            }
        })
        .context("Failed to bind the signaling port")?;

    if let Some(addr) = server.local_addr() {
        info!(%addr, "Signaling socket bound");
    }

    let (incoming_tx, incoming_rx) = mpsc::channel::<IncomingMessage>(32);
    let (decisions_tx, decisions_rx) = mpsc::unbounded_channel::<Decision>();

    let server_status = Arc::clone(&status);
    runtime.spawn(async move {
        if let Err(e) = server.run(incoming_tx).await {
            error!("Signaling server stopped: {e}");
            set_status(
                &server_status,
                Status::Failed {
                    reason: format!("Signaling server stopped: {e}"),
                },
            );
        }
    });

    let counters = SharedCounters::default();
    let paired = PairedStore::new(data_dir.join(PAIRED_FILE));
    let security = Security {
        paired: paired.clone(),
        fingerprint: certs.fingerprint().to_string(),
    };

    let loop_counters = Arc::clone(&counters);
    let loop_config = config.clone();
    let loop_status = Arc::clone(&status);
    let loop_frame = Arc::clone(&frame);
    runtime.spawn(async move {
        let mut session = SessionLoop::new(
            loop_config,
            loop_status,
            loop_frame,
            undiscoverable,
            security,
        );
        session.counters = loop_counters;
        session.run(incoming_rx, decisions_rx).await;
    });

    info!(port = config.port, "Discovery and signaling started");

    Ok(NetHandle {
        _runtime: runtime,
        _advertiser: advertiser,
        status,
        frame,
        decisions: decisions_tx,
        counters,
        paired,
    })
}

/// Builds the TXT record. Senders read it to decide if they can cast here.
fn txt_record(config: &AppConfig, fingerprint: &str) -> TxtRecord {
    TxtRecord {
        version: PROTOCOL_VERSION,
        display_name: config.display_name.clone(),
        capabilities: String::new(),
        video_codecs: "h264".to_string(),
        audio_codecs: String::new(),
        // The receiver scales the incoming video to the window. So this is the
        // maximum we tell senders, not the actual panel size.
        resolution: "1920x1080".to_string(),
        max_fps: config.framerate,
        fingerprint: fingerprint.to_string(),
        port: config.port,
    }
}

/// A sender which has asked to cast and is not yet let in.
struct Pending {
    reply: ConnectionHandle,
    display_name: String,
    framerate: u32,
    audio: bool,
    sender_id: String,
    /// Sender says it has a remembered secret for us.
    paired: bool,
    remember: bool,
    stage: Stage,
}

/// How far the sender has reached in getting let in.
enum Stage {
    /// Allow is not yet pressed.
    Consent,
    /// Allow is pressed and the code is on screen.
    Code(CodeExchange),
    /// Allow is pressed and we asked it to prove the remembered secret.
    Remembered { secret: String, nonce: String },
}

/// What is needed to check a code or a remembered sender.
struct Security {
    paired: PairedStore,
    /// Fingerprint of the certificate which the signaling server presents.
    fingerprint: String,
}

/// A sender which is let in, with its media session.
struct Active {
    connection: ConnectionId,
    reply: ConnectionHandle,
    display_name: String,
    /// Set once the SDP offer has come and the pipeline is built.
    media: Option<Media>,
}

/// GStreamer part of an accepted session.
struct Media {
    pipeline: ReceiverPipeline,
    peer: WebRtcPeer,
}

/// Keeps all session state and handles one message at a time.
struct SessionLoop {
    config: AppConfig,
    status: SharedStatus,
    frame: SharedFrame,
    pending: HashMap<ConnectionId, Pending>,
    active: Option<Active>,
    /// Reason for not being discoverable, if any. Startup reports it only once. If
    /// we do not keep it, the window goes back to `Waiting` after the first session
    /// and claims the receiver is discoverable when it never was.
    undiscoverable: Option<String>,
    security: Security,
    counters: SharedCounters,
}

impl SessionLoop {
    fn new(
        config: AppConfig,
        status: SharedStatus,
        frame: SharedFrame,
        undiscoverable: Option<String>,
        security: Security,
    ) -> Self {
        Self {
            config,
            status,
            frame,
            pending: HashMap::new(),
            active: None,
            undiscoverable,
            security,
            counters: SharedCounters::default(),
        }
    }

    async fn run(
        mut self,
        mut incoming: mpsc::Receiver<IncomingMessage>,
        mut decisions: mpsc::UnboundedReceiver<Decision>,
    ) {
        // GStreamer threads send WebRTC events on this channel. We pass them on to
        // the connection which owns the current session.
        let (webrtc_tx, mut webrtc_rx) = mpsc::unbounded_channel::<WebRtcEvent>();

        // The transport tells us about a dropped connection only by closing the reply
        // channel. Without this check, a sender which loses power would show as
        // connected forever.
        let mut liveness = tokio::time::interval(std::time::Duration::from_secs(2));
        liveness.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                Some(incoming) = incoming.recv() => {
                    self.handle_message(incoming, &webrtc_tx);
                }
                Some(decision) = decisions.recv() => {
                    self.handle_decision(decision);
                }
                Some(event) = webrtc_rx.recv() => {
                    self.handle_webrtc_event(event);
                }
                _ = liveness.tick() => {
                    self.drop_dead_connections();
                }
                else => break,
            }
        }

        debug!("Signaling message loop ended");
    }

    /// Handles one signaling message.
    fn handle_message(
        &mut self,
        incoming: IncomingMessage,
        webrtc_tx: &mpsc::UnboundedSender<WebRtcEvent>,
    ) {
        let IncomingMessage {
            message,
            reply,
            connection,
            peer,
        } = incoming;

        match message {
            SignalingMessage::SessionRequest {
                display_name,
                protocol_version,
                capabilities,
                sender_id,
                paired,
            } => self.handle_session_request(
                connection,
                peer,
                reply,
                display_name,
                protocol_version,
                capabilities,
                sender_id,
                paired,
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
                    self.tear_down(SessionEndReason::UserStopped);
                } else {
                    warn!(%connection, "Ignoring SessionEnd from a non-owning connection");
                }
                if self.pending.remove(&connection).is_some() && self.active.is_none() {
                    self.reset_status();
                }
            }

            other => {
                debug!(msg = ?std::mem::discriminant(&other), "Unhandled signaling message");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_session_request(
        &mut self,
        connection: ConnectionId,
        peer: SocketAddr,
        reply: ConnectionHandle,
        display_name: String,
        protocol_version: u32,
        capabilities: Capabilities,
        sender_id: String,
        paired: bool,
    ) {
        if protocol_version != PROTOCOL_VERSION {
            warn!(
                sender = %display_name,
                theirs = protocol_version,
                ours = PROTOCOL_VERSION,
                "Rejecting session: protocol version mismatch"
            );
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::VersionMismatch,
            });
            return;
        }

        if !capabilities.video_codecs.iter().any(|c| c == "h264") {
            warn!(sender = %display_name, "Rejecting session: no H.264 support");
            reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::NoCompatibleCodecs,
            });
            return;
        }

        // One screen, so one session. The second sender gets a refusal, it does
        // not silently replace the first.
        if let Some(active) = &self.active {
            if active.connection != connection {
                warn!(sender = %display_name, "Rejecting session: already casting");
                reply.send(SignalingMessage::SessionReject {
                    reason: RejectReason::Busy,
                });
                return;
            }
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
        if let Some((pending_id, existing)) = self.pending.iter().next() {
            if *pending_id != connection {
                warn!(
                    sender = %display_name,
                    waiting_on = %existing.display_name,
                    "Rejecting session: a consent prompt is already on screen"
                );
                reply.send(SignalingMessage::SessionReject {
                    reason: RejectReason::Busy,
                });
                return;
            }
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

        set_status(
            &self.status,
            Status::PendingConsent {
                sender_name: display_name.clone(),
                connection,
            },
        );

        self.pending.insert(
            connection,
            Pending {
                reply,
                display_name,
                framerate,
                audio: capabilities.audio_codecs.iter().any(|c| c == "opus"),
                sender_id,
                paired,
                remember: false,
                stage: Stage::Consent,
            },
        );
    }

    /// Applies the user's Allow or Deny to a pending request.
    fn handle_decision(&mut self, decision: Decision) {
        let connection = decision.connection;
        let Some(pending) = self.pending.get_mut(&connection) else {
            debug!(%connection, "Consent answer for a request that is no longer pending");
            return;
        };

        if !decision.accept {
            info!(sender = %pending.display_name, "User denied the cast");
            self.reject(connection, RejectReason::Denied);
            return;
        }
        if !matches!(pending.stage, Stage::Consent) {
            debug!(%connection, "Already approved");
            return;
        }
        pending.remember = decision.remember;

        let remembered = pending
            .paired
            .then(|| self.security.paired.secret(&pending.sender_id))
            .flatten();
        if let Some(secret) = remembered {
            info!(sender = %pending.display_name, "Approved; checking the remembered device");
            let nonce = pairing::random_hex();
            pending.reply.send(SignalingMessage::AuthChallenge {
                nonce: nonce.clone(),
            });
            let sender_name = pending.display_name.clone();
            pending.stage = Stage::Remembered { secret, nonce };
            set_status(&self.status, Status::Negotiating { sender_name });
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
            },
        );
        pending.stage = Stage::Code(exchange);
    }

    /// Checks the code answer from the sender. Only one try is given. A wrong code
    /// ends the request, so each guess needs Allow to be pressed again.
    fn handle_code_answer(&mut self, connection: ConnectionId, message: &str, proof: &str) {
        let Some(mut pending) = self.pending.remove(&connection) else {
            return;
        };
        let Stage::Code(exchange) = std::mem::replace(&mut pending.stage, Stage::Consent) else {
            warn!(%connection, "Ignoring a code answer that was not asked for");
            self.pending.insert(connection, pending);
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

        pending.reply.send(SignalingMessage::PairingConfirm {
            confirm: key.proof(Side::Receiver),
            receiver_cert_fingerprint: self.security.fingerprint.clone(),
        });
        if pending.remember {
            if let Err(e) = self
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
    fn handle_remembered_answer(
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
    fn reject(&mut self, connection: ConnectionId, reason: RejectReason) {
        if let Some(pending) = self.pending.remove(&connection) {
            pending
                .reply
                .send(SignalingMessage::SessionReject { reason });
        }
        self.reset_status();
    }

    /// Starts the session once the sender has crossed both gates.
    fn admit(&mut self, connection: ConnectionId, pending: Pending) {
        pending.reply.send(SignalingMessage::SessionAccept {
            receiver_id: self.config.display_name.clone(),
            negotiated: NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: pending.audio.then(|| "opus".to_string()),
                max_bitrate_kbps: self.config.max_bitrate_kbps,
                framerate: pending.framerate,
            },
        });

        set_status(
            &self.status,
            Status::Negotiating {
                sender_name: pending.display_name.clone(),
            },
        );

        self.active = Some(Active {
            connection,
            reply: pending.reply,
            display_name: pending.display_name,
            media: None,
        });
    }

    /// Builds the media pipeline and answers the offer.
    fn handle_offer(
        &mut self,
        connection: ConnectionId,
        sdp: &str,
        webrtc_tx: &mpsc::UnboundedSender<WebRtcEvent>,
    ) {
        let Some(active) = &mut self.active else {
            warn!(%connection, "Ignoring an SDP offer with no approved session");
            return;
        };
        if active.connection != connection {
            warn!(%connection, "Ignoring an SDP offer from a non-owning connection");
            return;
        }
        if active.media.is_some() {
            warn!(%connection, "Ignoring a second SDP offer — renegotiation is not supported");
            return;
        }

        let frame_slot = Arc::clone(&self.frame);
        let pipeline = match ReceiverPipeline::with_frame_handler(Arc::new(move |frame| {
            store_frame(&frame_slot, frame);
        })) {
            Ok(p) => p,
            Err(e) => {
                error!("Failed to build the receiver pipeline: {e:#}");
                self.fail(&format!("Could not start video: {e}"));
                return;
            }
        };

        if let Err(e) = pipeline.setup_bus_watch(log_bus_message) {
            warn!("Could not watch the receiver pipeline bus: {e:#}");
        }

        let peer = WebRtcPeer::new(pipeline.webrtcbin(), Role::Answerer, webrtc_tx.clone());

        // Pipeline must be playing before we create the answer. Else webrtcbin has
        // no clock and gives no ICE candidates.
        if let Err(e) = pipeline.start() {
            error!("Failed to start the receiver pipeline: {e:#}");
            self.fail(&format!("Could not start video: {e}"));
            return;
        }

        if let Err(e) = peer.set_remote_description(SdpKind::Offer, sdp) {
            error!("Failed to apply the sender's offer: {e:#}");
            self.fail(&format!("Could not accept the video offer: {e}"));
            return;
        }

        info!(%connection, "SDP offer accepted — answering");
        if let Ok(mut counters) = self.counters.lock() {
            *counters = Some(pipeline.counters());
        }
        active.media = Some(Media { pipeline, peer });
    }

    /// Sends a WebRTC event to the sender, or shows it in the UI.
    fn handle_webrtc_event(&mut self, event: WebRtcEvent) {
        let Some(active) = &self.active else {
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
                let sender_name = active.display_name.clone();
                set_status(&self.status, Status::Streaming { sender_name });
            }
            WebRtcEvent::Disconnected => {
                info!("Media session disconnected");
                self.tear_down(SessionEndReason::NetworkLost);
            }
            WebRtcEvent::Failed(reason) => {
                error!(%reason, "Media session failed");
                self.fail_with(&reason, SessionEndReason::NetworkLost);
            }
        }
    }

    /// Ends sessions and prompts of senders which have gone away.
    fn drop_dead_connections(&mut self) {
        let waiting = self.pending.len();
        self.pending.retain(|connection, pending| {
            let alive = pending.reply.is_connected();
            if !alive {
                info!(%connection, sender = %pending.display_name, "Pending sender disconnected");
            }
            alive
        });

        let active_dead = self
            .active
            .as_ref()
            .is_some_and(|a| !a.reply.is_connected());
        if active_dead {
            info!("Sender disconnected — ending the session");
            self.tear_down(SessionEndReason::NetworkLost);
            return;
        }

        // If the sender has gone, its prompt, code or check must be removed from
        // the screen. Else the user would approve a device which is not there.
        if self.pending.len() < waiting && self.active.is_none() {
            self.reset_status();
        }
    }

    /// Media of `connection`, only if it owns the active session.
    fn media_for(&self, connection: ConnectionId) -> Option<&Media> {
        let active = self.active.as_ref()?;
        (active.connection == connection).then_some(active.media.as_ref()?)
    }

    fn owns_session(&self, connection: ConnectionId) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.connection == connection)
    }

    /// Ends the session and goes back to the waiting page.
    ///
    /// `reason` is sent to the sender and it acts on it. After a lost network it
    /// reconnects, after a deliberate stop it does not.
    fn tear_down(&mut self, reason: SessionEndReason) {
        if let Some(active) = self.active.take() {
            if let Some(media) = &active.media {
                if let Err(e) = media.pipeline.stop() {
                    warn!("Failed to stop the receiver pipeline: {e:#}");
                }
            }
            active.reply.send(SignalingMessage::SessionEnd { reason });
        }
        clear_frame(&self.frame);
        self.reset_status();
    }

    /// Ends the session for a fault which will only repeat on retry.
    fn fail(&mut self, reason: &str) {
        self.fail_with(reason, SessionEndReason::Error);
    }

    /// Ends the session and shows the reason.
    fn fail_with(&mut self, reason: &str, end_reason: SessionEndReason) {
        if let Some(active) = self.active.take() {
            if let Some(media) = &active.media {
                let _ = media.pipeline.stop();
            }
            active
                .reply
                .send(SignalingMessage::SessionEnd { reason: end_reason });
        }
        clear_frame(&self.frame);
        set_status(
            &self.status,
            Status::Failed {
                reason: reason.to_string(),
            },
        );
    }

    /// Goes back to `Waiting`, but keeps the startup failure if there was one.
    fn reset_status(&self) {
        let next = match &self.undiscoverable {
            Some(reason) => Status::Failed {
                reason: reason.clone(),
            },
            None => Status::Waiting,
        };
        set_status(&self.status, next);
    }
}

fn store_frame(slot: &SharedFrame, frame: VideoFrame) {
    match slot.lock() {
        Ok(mut guard) => {
            guard.frame = Some(frame);
            guard.sequence = guard.sequence.wrapping_add(1);
        }
        Err(e) => warn!("Frame slot poisoned, dropping frame: {e}"),
    }
}

fn clear_frame(slot: &SharedFrame) {
    if let Ok(mut guard) = slot.lock() {
        guard.frame = None;
        guard.sequence = guard.sequence.wrapping_add(1);
    }
}

/// Milliseconds since the Unix epoch. Gives 0 if the clock is before it.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn set_status(status: &SharedStatus, next: Status) {
    match status.lock() {
        Ok(mut guard) => *guard = next,
        // Lock is poisoned means a task panicked while updating. Status is only
        // for display, so skip the update and keep the window running.
        Err(e) => warn!("Status lock poisoned, dropping update: {e}"),
    }
}

#[cfg(test)]
mod consent_tests {
    use super::*;

    /// Test `SessionLoop` has no advertising failure. `handle_message` is
    /// synchronous, so a session can be tested without a runtime or socket.
    const FINGERPRINT: &str = "aabbccdd";

    /// Paired-device file which no other test shares.
    fn security() -> Security {
        let path = std::env::temp_dir().join(format!("openplay-test-{}", pairing::random_hex()));
        Security {
            paired: PairedStore::new(path),
            fingerprint: FINGERPRINT.to_string(),
        }
    }

    fn loop_under_test() -> SessionLoop {
        SessionLoop::new(
            AppConfig::default(),
            Arc::new(Mutex::new(Status::Waiting)),
            Arc::new(Mutex::new(FrameSlot::default())),
            None,
            security(),
        )
    }

    fn request(display_name: &str) -> SignalingMessage {
        SignalingMessage::SessionRequest {
            display_name: display_name.to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities::default(),
            sender_id: "sender-1".to_string(),
            paired: false,
        }
    }

    fn incoming(
        message: SignalingMessage,
        reply: &ConnectionHandle,
        connection: ConnectionId,
    ) -> IncomingMessage {
        IncomingMessage {
            message,
            reply: reply.clone(),
            connection,
            peer: "192.0.2.1:5000".parse().unwrap(),
        }
    }

    fn status_of(session: &SessionLoop) -> Status {
        session.status.lock().unwrap().clone()
    }

    /// Regression guard. Earlier the second request overwrote the status cell. The
    /// prompt being read silently changed to another sender, and pressing Allow
    /// would have approved that one.
    #[test]
    fn a_second_sender_cannot_replace_the_prompt_on_screen() {
        let mut session = loop_under_test();
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();

        let first_id = ConnectionId::for_test(1);
        let (first, _first_rx) = ConnectionHandle::for_test(first_id, 8);
        session.handle_message(incoming(request("Alice"), &first, first_id), &webrtc_tx);

        let second_id = ConnectionId::for_test(2);
        let (second, mut second_rx) = ConnectionHandle::for_test(second_id, 8);
        session.handle_message(incoming(request("Mallory"), &second, second_id), &webrtc_tx);

        assert_eq!(
            status_of(&session),
            Status::PendingConsent {
                sender_name: "Alice".to_string(),
                connection: first_id,
            },
            "the prompt must still name the sender the user is looking at"
        );
        assert!(matches!(
            second_rx.try_recv(),
            Ok(SignalingMessage::SessionReject {
                reason: RejectReason::Busy
            })
        ));
        assert!(!session.pending.contains_key(&second_id));
    }

    /// A sender may resend its request. That retry must not be refused like a
    /// second sender.
    #[test]
    fn the_pending_sender_may_repeat_its_own_request() {
        let mut session = loop_under_test();
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();

        let id = ConnectionId::for_test(1);
        let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
        session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
        session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);

        assert!(rx.try_recv().is_err(), "no rejection should have been sent");
        assert_eq!(
            status_of(&session),
            Status::PendingConsent {
                sender_name: "Alice".to_string(),
                connection: id,
            }
        );
    }

    /// If the sender of a prompt vanishes, the receiver must not stay locked. The
    /// liveness tick removes the prompt and the next sender gets a prompt as usual.
    #[test]
    fn a_dead_prompt_does_not_wedge_the_receiver() {
        let mut session = loop_under_test();
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();

        let first_id = ConnectionId::for_test(1);
        let (first, first_rx) = ConnectionHandle::for_test(first_id, 8);
        session.handle_message(incoming(request("Alice"), &first, first_id), &webrtc_tx);

        drop(first_rx);
        session.drop_dead_connections();
        assert_eq!(status_of(&session), Status::Waiting);

        let second_id = ConnectionId::for_test(2);
        let (second, mut second_rx) = ConnectionHandle::for_test(second_id, 8);
        session.handle_message(incoming(request("Bob"), &second, second_id), &webrtc_tx);

        assert!(second_rx.try_recv().is_err(), "Bob should not be rejected");
        assert_eq!(
            status_of(&session),
            Status::PendingConsent {
                sender_name: "Bob".to_string(),
                connection: second_id,
            }
        );
    }

    /// If advertising never worked, ending a session must not show `Waiting`,
    /// because that reads as "discoverable".
    #[test]
    fn an_undiscoverable_receiver_keeps_saying_so_between_sessions() {
        let reason = "Not discoverable on this network".to_string();
        let session = SessionLoop::new(
            AppConfig::default(),
            Arc::new(Mutex::new(Status::Waiting)),
            Arc::new(Mutex::new(FrameSlot::default())),
            Some(reason.clone()),
            security(),
        );

        session.reset_status();

        assert_eq!(status_of(&session), Status::Failed { reason });
    }

    const CONNECTION: u64 = 7;

    fn allow(session: &mut SessionLoop, remember: bool) {
        session.handle_decision(Decision {
            connection: ConnectionId::for_test(CONNECTION),
            accept: true,
            remember,
        });
    }

    fn shown_code(session: &SessionLoop) -> String {
        match status_of(session) {
            Status::ShowingCode { code, .. } => code,
            other => panic!("expected a code on screen, got {other:?}"),
        }
    }

    /// Sends a request, presses Allow, then answers with `typed`, or with the code
    /// on screen. Returns the secret which the sender remembers.
    fn pair(
        session: &mut SessionLoop,
        typed: Option<&str>,
        remember: bool,
    ) -> (mpsc::Receiver<SignalingMessage>, String) {
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        let id = ConnectionId::for_test(CONNECTION);
        let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
        session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
        assert!(rx.try_recv().is_err(), "nothing is sent before Allow");

        allow(session, remember);
        let Ok(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = rx.try_recv() else {
            panic!("expected a pairing challenge");
        };

        let code = typed.map_or_else(|| shown_code(session), str::to_string);
        let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
        let key = exchange.finish(&receiver_pub_ecdh).unwrap();
        let answer = SignalingMessage::PairingResponse {
            sender_pub_ecdh: message,
            pin_proof: key.proof(Side::Sender),
        };
        session.handle_message(incoming(answer, &reply, id), &webrtc_tx);
        // Keep the reply channel open, else the session is not counted as alive.
        std::mem::forget(reply);
        (rx, key.remembered_secret())
    }

    #[test]
    fn allow_alone_does_not_start_a_session() {
        let mut session = loop_under_test();
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        let id = ConnectionId::for_test(CONNECTION);
        let (reply, _rx) = ConnectionHandle::for_test(id, 8);
        session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);

        allow(&mut session, true);
        allow(&mut session, true);

        assert!(session.active.is_none());
        assert_eq!(shown_code(&session).len(), pairing::CODE_DIGITS);
    }

    #[test]
    fn the_right_code_starts_the_session() {
        let mut session = loop_under_test();
        let (mut rx, secret) = pair(&mut session, None, true);

        assert!(matches!(
            rx.try_recv(),
            Ok(SignalingMessage::PairingConfirm { .. })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(SignalingMessage::SessionAccept { .. })
        ));
        assert!(session.active.is_some());
        assert_eq!(session.security.paired.secret("sender-1"), Some(secret));
    }

    #[test]
    fn a_wrong_code_ends_the_request() {
        let mut session = loop_under_test();
        let (mut rx, _) = pair(&mut session, Some("not-it"), true);

        assert!(matches!(
            rx.try_recv(),
            Ok(SignalingMessage::SessionReject {
                reason: RejectReason::WrongCode
            })
        ));
        assert!(session.active.is_none());
        assert!(session.pending.is_empty());
        assert_eq!(session.security.paired.count(), 0);
        assert_eq!(status_of(&session), Status::Waiting);
    }

    #[test]
    fn a_sender_is_not_remembered_when_the_box_is_unticked() {
        let mut session = loop_under_test();
        let _ = pair(&mut session, None, false);
        assert_eq!(session.security.paired.count(), 0);
    }

    #[test]
    fn a_sender_which_leaves_during_the_check_does_not_wedge_the_screen() {
        let mut session = loop_under_test();
        session
            .security
            .paired
            .remember("sender-1", "secret")
            .unwrap();
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        let id = ConnectionId::for_test(CONNECTION);
        let (reply, rx) = ConnectionHandle::for_test(id, 8);
        let mut message = request("Alice");
        if let SignalingMessage::SessionRequest { paired, .. } = &mut message {
            *paired = true;
        }
        session.handle_message(incoming(message, &reply, id), &webrtc_tx);
        allow(&mut session, true);

        drop(rx);
        session.drop_dead_connections();

        assert_eq!(status_of(&session), Status::Waiting);
    }

    /// A remembered device skips only the code, never the prompt.
    #[test]
    fn a_remembered_sender_still_waits_for_allow_then_needs_no_code() {
        let mut session = loop_under_test();
        session
            .security
            .paired
            .remember("sender-1", "secret")
            .unwrap();

        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        let id = ConnectionId::for_test(CONNECTION);
        let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
        let mut message = request("Alice");
        if let SignalingMessage::SessionRequest { paired, .. } = &mut message {
            *paired = true;
        }
        session.handle_message(incoming(message, &reply, id), &webrtc_tx);
        assert!(rx.try_recv().is_err(), "nothing is sent before Allow");

        allow(&mut session, true);
        let Ok(SignalingMessage::AuthChallenge { nonce }) = rx.try_recv() else {
            panic!("expected an authentication challenge");
        };
        let answer = SignalingMessage::AuthResponse {
            nonce: "mine".to_string(),
            proof: pairing::auth_proof("secret", Side::Sender, &nonce, "mine", FINGERPRINT),
        };
        session.handle_message(incoming(answer, &reply, id), &webrtc_tx);

        assert!(matches!(
            rx.try_recv(),
            Ok(SignalingMessage::AuthConfirm { .. })
        ));
        assert!(session.active.is_some());
    }
}
