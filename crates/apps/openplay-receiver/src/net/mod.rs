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
//! Up to `max_screens` approved senders are shown together. Only one prompt or
//! code is on screen at a time: a second sender is refused with
//! [`RejectReason::Busy`] while there is one, and when the screen is full.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use openplay_abilities::{LinkPromptId, PickUpLink, PromptId};
use openplay_common::{AppConfig, PROTOCOL_VERSION};
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, Side};
use openplay_crypto::CertificateManager;
use openplay_discovery::{ReceiverAdvertiser, TxtRecord};
use openplay_pipeline::{
    bus_handler_with_events, AudioControl, ReceiverPipeline, Role, SdpKind, StreamCounters,
    VideoFrame, WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{
    Capabilities, NegotiatedParams, RejectReason, SessionEndReason, SignalingMessage, MAX_WAIT_SECS,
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
        /// It came over the internet through a relay, not from this network.
        via_relay: bool,
        /// It asks to send files only: no picture and no sound will come.
        files_only: bool,
    },
    /// Approved. Waiting for the code below to be typed at the sender.
    ShowingCode {
        sender_name: String,
        code: String,
        connection: ConnectionId,
        /// As for [`Status::PendingConsent`].
        via_relay: bool,
    },
    /// Startup failed, so this receiver is not discoverable.
    Failed { reason: String },
}

/// Status shared between the async tasks (writers) and the egui window (reader).
pub type SharedStatus = Arc<Mutex<Status>>;

/// When a sender was last refused for speaking another protocol version, for
/// the window's note (#229). Only the time is kept: the request is refused
/// before Allow, so nothing the sender chose is shown.
pub type VersionRefused = Arc<Mutex<Option<std::time::Instant>>>;

/// How long the window's note about another version stays up.
pub const VERSION_NOTE: std::time::Duration = std::time::Duration::from_secs(60);

/// Latest decoded frame. The counter tells the window whether it has already
/// uploaded this frame.
#[derive(Default)]
pub struct FrameSlot {
    pub frame: Option<VideoFrame>,
    pub sequence: u64,
}

/// Frame slot shared with the window. A GStreamer thread writes to it.
pub type SharedFrame = Arc<Mutex<FrameSlot>>;

/// One sender which is let in, as the window shows it.
#[derive(Clone)]
pub struct Tile {
    pub id: ConnectionId,
    pub sender_name: String,
    /// Media connection is up.
    pub connected: bool,
    pub frame: SharedFrame,
    pub counters: Option<Arc<StreamCounters>>,
    /// The sender's offer had no video line (Sound Only), so no picture will
    /// come. False until the offer has been read.
    pub audio_only: bool,
    /// Volume and mute of this sender's sound. `None` until the pipeline exists.
    pub audio: Option<AudioControl>,
    /// The sender was let in to send files only ("Quick Send" without a
    /// cast): no picture and no sound will ever come on this session.
    pub files_only: bool,
}

/// All the senders on screen now, in the order they joined.
pub type SharedTiles = Arc<Mutex<Vec<Tile>>>;

/// Why the window's page of a fault is up, where it tells them apart
/// (`window/errors.rs`).
pub(crate) const NOT_LISTED: &str =
    "Not discoverable on this network — senders must be pointed here by address";
pub(crate) const SERVER_STOPPED: &str = "Signaling server stopped";
pub(crate) const BIND_FAILED: &str = "Failed to bind the signaling port";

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

/// What the window asks the session loop to do.
#[derive(Debug, Clone)]
enum Command {
    Decide(Decision),
    /// Take one sender off the screen.
    Disconnect(ConnectionId),
    /// The answer to "Allow this device to send you files?".
    FilesDecide {
        connection: ConnectionId,
        prompt: PromptId,
        allow: bool,
    },
    /// The answer to an offered transfer, or Cancel on a running one.
    Transfer(ConnectionId, files::TransferCommand),
    /// Stop letting this device send files. Its cast carries on.
    FilesStop(ConnectionId),
    /// Reach was turned off: no prompt from the relay may stay.
    ReachOff,
    /// The answer to "Share clipboards with this device?".
    ClipboardDecide {
        connection: ConnectionId,
        prompt: PromptId,
        allow: bool,
    },
    /// "Send clipboard" was pressed and the window read this text.
    ClipboardSend(ConnectionId, ClipboardText),
    /// Stop sharing clipboards with this device. Its cast carries on.
    ClipboardStop(ConnectionId),
    /// The answer to a touch control, camera, notices or links question.
    PhoneDecide {
        connection: ConnectionId,
        prompt: PromptId,
        ability: openplay_abilities::Ability,
        allow: bool,
    },
    /// Stop one of those for this device. Its cast carries on.
    PhoneStop(ConnectionId, openplay_abilities::Ability),
    /// The window drew the "being controlled" indicator.
    InputDrawn(ConnectionId),
    /// "Show this phone's notices" was switched.
    NoticesShow(ConnectionId, bool),
    /// Open or Dismiss was pressed on the link that waits (Pick Up).
    LinkAnswer {
        connection: ConnectionId,
        link: LinkPromptId,
        open: bool,
    },
    /// "Send link" was pressed. A `PickUpLink` prints nothing of itself in
    /// `Debug`, so a logged command never shows the link.
    LinkSend(ConnectionId, PickUpLink),
}

/// Clipboard text on its way from the window to the session loop. Its
/// `Debug` shows the length only, so a logged command never shows the text.
#[derive(Clone)]
struct ClipboardText(String);

impl std::fmt::Debug for ClipboardText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipboardText({} bytes)", self.0.len())
    }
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
    tiles: SharedTiles,
    commands: mpsc::UnboundedSender<Command>,
    paired: PairedStore,
    files: SharedFiles,
    reach: reach::ReachControl,
    clipboard: SharedClipboardView,
    phone: SharedPhoneView,
    apple: crate::airplay_rx::AppleScreen,
    has_pending: Arc<std::sync::atomic::AtomicBool>,
    version_refused: VersionRefused,
}

#[cfg(any(test, feature = "probe"))]
impl NetHandle {
    /// A handle with nothing behind it, for window tests and the picture
    /// example. The second value gives what the window asked for, one per call.
    pub(crate) fn for_test(
        clipboard: SharedClipboardView,
    ) -> (Self, impl FnMut() -> Option<(ConnectionId, String)>) {
        let (commands, mut sent) = mpsc::unbounded_channel();
        let net = Self {
            _runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime"),
            _advertiser: None,
            status: Arc::new(Mutex::new(Status::Waiting)),
            tiles: SharedTiles::default(),
            commands,
            paired: PairedStore::new(std::path::PathBuf::new()),
            files: SharedFiles::default(),
            reach: reach::ReachControl::new(
                openplay_signaling::StreamFeed::unconnected_for_test(),
                1,
                SharedTiles::default(),
            ),
            clipboard,
            phone: SharedPhoneView::default(),
            apple: Default::default(),
            has_pending: Default::default(),
            version_refused: Default::default(),
        };
        let next = move || match sent.try_recv() {
            Ok(Command::ClipboardSend(connection, text)) => Some((connection, text.0)),
            Ok(Command::ClipboardDecide {
                connection, allow, ..
            }) => Some((connection, format!("decide {allow}"))),
            Ok(Command::NoticesShow(connection, show)) => {
                Some((connection, format!("notices {show}")))
            }
            Ok(Command::FilesDecide {
                connection, allow, ..
            }) => Some((connection, format!("files {allow}"))),
            Ok(Command::Transfer(connection, files::TransferCommand::Decide { allow, .. })) => {
                Some((connection, format!("offer {allow}")))
            }
            Ok(Command::PhoneDecide {
                connection, allow, ..
            }) => Some((connection, format!("phone {allow}"))),
            Ok(Command::LinkAnswer {
                connection, open, ..
            }) => Some((connection, format!("open {open}"))),
            Ok(Command::LinkSend(connection, link)) => Some((connection, link.url().to_string())),
            _ => None,
        };
        (net, next)
    }

    /// Puts made-up casts and questions on the window.
    pub(crate) fn show_for_test(&self, tiles: Vec<Tile>, files: FilesView, phone: PhoneView) {
        *self.tiles.lock().expect("tiles") = tiles;
        *self.files.lock().expect("files") = files;
        *self.phone.lock().expect("phone") = phone;
    }

    /// Shows Reach at `view`, with no relay behind it.
    pub(crate) fn reach_for_test(&self, view: ReachView) {
        self.reach.show_for_test(self._runtime.handle(), view);
    }

    /// Reads the remembered devices from `path` instead of nowhere.
    #[cfg(test)]
    pub(crate) fn paired_for_test(&mut self, path: std::path::PathBuf) {
        self.paired = PairedStore::new(path);
    }

    /// As if a sender with another version had just been refused.
    pub(crate) fn refuse_version_for_test(&self) {
        *self.version_refused.lock().expect("version") = Some(std::time::Instant::now());
    }
}

impl NetHandle {
    /// Status cell which the window reads every frame.
    pub fn status(&self) -> SharedStatus {
        Arc::clone(&self.status)
    }

    /// A sender with another OpenPlay version was refused in the last
    /// [`VERSION_NOTE`]: the window says so, since the sender's window is not
    /// in front of the person at this one.
    pub fn refused_other_version(&self) -> bool {
        self.version_refused
            .lock()
            .ok()
            .and_then(|at| *at)
            .is_some_and(|at| at.elapsed() < VERSION_NOTE)
    }

    /// Senders on screen now.
    pub fn tiles(&self) -> Vec<Tile> {
        self.tiles.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// Ends the session of one sender.
    pub fn disconnect(&self, connection: ConnectionId) {
        self.send(Command::Disconnect(connection));
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            warn!("Consent channel closed — the signaling loop is gone");
        }
    }

    /// What to show about files: a device asking to send, and the transfer.
    pub fn files(&self) -> FilesView {
        self.files.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Answers "Allow this device to send you files?". The connection and the
    /// prompt come from the `FilesAsk` on screen, so the answer cannot reach
    /// another device or a later question.
    pub fn decide_files(&self, connection: ConnectionId, prompt: PromptId, allow: bool) {
        self.send(Command::FilesDecide {
            connection,
            prompt,
            allow,
        });
    }

    /// Accepts or declines the offer `offer` of `connection`, as named by the
    /// `TransferStage::Offered` on screen.
    pub fn decide_transfer(&self, connection: ConnectionId, offer: u64, allow: bool) {
        self.send(Command::Transfer(
            connection,
            files::TransferCommand::Decide { offer, allow },
        ));
    }

    /// Cancels the running transfer of `connection`.
    pub fn cancel_transfer(&self, connection: ConnectionId) {
        self.send(Command::Transfer(
            connection,
            files::TransferCommand::Cancel,
        ));
    }

    /// Stops letting `connection` send files. Its cast carries on.
    pub fn stop_files(&self, connection: ConnectionId) {
        self.send(Command::FilesStop(connection));
    }

    /// Takes a finished transfer's result off the screen.
    pub fn dismiss_transfer(&self) {
        if let Ok(mut view) = self.files.lock() {
            if view.transfer.as_ref().is_some_and(|t| {
                matches!(
                    t.stage,
                    TransferStage::Saved { .. } | TransferStage::Ended { .. }
                )
            }) {
                view.transfer = None;
            }
        }
    }

    /// Turns Reach on: senders on other networks can come in through a relay.
    pub fn reach_on(&self, settings: ReachSettings) {
        self.reach.turn_on(self._runtime.handle(), settings);
    }

    /// Turns Reach off. The ID on screen stops working. Running casts carry on.
    pub fn reach_off(&self) {
        self.reach.turn_off();
        self.send(Command::ReachOff);
    }

    /// What to show about Reach.
    pub fn reach(&self) -> ReachView {
        self.reach.view()
    }

    /// Whether a cast on screen came through a relay.
    pub fn has_relayed_cast(&self) -> bool {
        self.reach.has_cast()
    }

    /// What to show about the clipboard: a device asking to share, and who
    /// it is shared with. Text that arrived is not in this copy; take it
    /// with [`Self::take_arrived_clipboard`].
    pub fn clipboard(&self) -> ClipboardView {
        self.clipboard
            .lock()
            .map(|v| ClipboardView {
                arrived: None,
                ..v.clone()
            })
            .unwrap_or_default()
    }

    /// Text from another device that waits to be put on the clipboard, only
    /// once.
    pub fn take_arrived_clipboard(&self) -> Option<ArrivedText> {
        self.clipboard.lock().ok()?.arrived.take()
    }

    /// Takes the clipboard note off the screen.
    pub fn dismiss_clipboard_note(&self) {
        if let Ok(mut view) = self.clipboard.lock() {
            view.note = None;
        }
    }

    /// Answers "Share clipboards with this device?". The connection and the
    /// prompt come from the `ClipboardAsk` on screen, so the answer cannot
    /// reach another device or a later question.
    pub fn decide_clipboard(&self, connection: ConnectionId, prompt: PromptId, allow: bool) {
        self.send(Command::ClipboardDecide {
            connection,
            prompt,
            allow,
        });
    }

    /// Sends `text`, which the window just read from the clipboard because
    /// its user pressed "Send clipboard", to `connection`.
    pub fn send_clipboard(&self, connection: ConnectionId, text: String) {
        self.send(Command::ClipboardSend(connection, ClipboardText(text)));
    }

    /// Stops sharing clipboards with `connection`. Its cast carries on.
    pub fn stop_clipboard(&self, connection: ConnectionId) {
        self.send(Command::ClipboardStop(connection));
    }

    /// What to show about touch control, Camera Link, Notice Sync and Pick
    /// Up.
    pub fn phone(&self) -> PhoneView {
        self.phone.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Answers the touch control, camera, notices or links question on screen.
    pub fn decide_phone(&self, ask: &PhoneAsk, allow: bool) {
        self.send(Command::PhoneDecide {
            connection: ask.connection,
            prompt: ask.prompt,
            ability: ask.ability,
            allow,
        });
    }

    /// Stops `ability` for `connection`: control comes back, the camera
    /// goes off, its notices come down, or no more links cross. The cast
    /// carries on.
    pub fn stop_phone(&self, connection: ConnectionId, ability: openplay_abilities::Ability) {
        self.send(Command::PhoneStop(connection, ability));
    }

    /// Tells the session the "being controlled" indicator is on screen.
    pub fn input_indicator_drawn(&self, connection: ConnectionId) {
        self.send(Command::InputDrawn(connection));
    }

    /// Switches "Show this phone's notices" for `connection`.
    pub fn show_notices(&self, connection: ConnectionId, show: bool) {
        self.send(Command::NoticesShow(connection, show));
    }

    /// Opens or dismisses the link on screen. `link` names it, so the answer
    /// cannot reach another one.
    pub fn answer_link(&self, connection: ConnectionId, link: LinkPromptId, open: bool) {
        self.send(Command::LinkAnswer {
            connection,
            link,
            open,
        });
    }

    /// Sends `link`, which a person here typed or pasted, to `connection`.
    pub fn send_link(&self, connection: ConnectionId, link: PickUpLink) {
        self.send(Command::LinkSend(connection, link));
    }

    /// Tells the session whether a question is on screen; touch control is
    /// paused while one is. Called by the window on every frame.
    pub fn set_question_on_screen(&self, on_screen: bool) {
        if let Ok(mut view) = self.phone.lock() {
            view.question_on_screen = on_screen;
        }
    }

    /// Takes the phone abilities' note off the screen.
    pub fn dismiss_phone_note(&self) {
        if let Ok(mut view) = self.phone.lock() {
            view.note = None;
        }
    }

    /// Senders which can skip the code.
    pub fn paired(&self) -> &PairedStore {
        &self.paired
    }

    /// The Apple receiver's prompt, code and cast, which this side checks
    /// before it raises a prompt of its own.
    pub(crate) fn apple_screen(&self) -> crate::airplay_rx::AppleScreen {
        self.apple.clone()
    }

    /// What an Apple device must not interrupt.
    pub(crate) fn openplay_side(&self) -> crate::airplay_rx::OpenPlaySide {
        crate::airplay_rx::OpenPlaySide {
            status: Arc::clone(&self.status),
            tiles: Arc::clone(&self.tiles),
            pending: Arc::clone(&self.has_pending),
        }
    }

    /// Answers a pending consent prompt. Refusing also cancels a code which is
    /// on screen.
    ///
    /// The connection id comes from the `Status::PendingConsent` which the window
    /// is showing. So the answer cannot go to a different sender which connected in
    /// between.
    pub fn decide(&self, connection: ConnectionId, accept: bool, remember: bool) {
        let decision = Decision {
            connection,
            accept,
            remember,
        };
        self.send(Command::Decide(decision));
    }
}

/// Starts mDNS advertisement, the signaling server and the session loop.
///
/// Failure to advertise is not fatal, because a sender which is given the
/// address by hand can still connect. So both parts report errors separately
/// and the app is not aborted.
pub fn start(config: &AppConfig) -> Result<NetHandle> {
    start_inner(config, |_| {})
}

/// [`start`], with `install` run on the session loop before its first
/// message: the `probe` feature puts fakes in place of the system services.
fn start_inner(
    config: &AppConfig,
    install: impl FnOnce(&mut SessionLoop) + Send + 'static,
) -> Result<NetHandle> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to build the tokio runtime")?;

    let data_dir = openplay_common::data_dir();
    let certs = CertificateManager::load_or_generate(&data_dir)
        .context("Failed to load or generate the TLS certificate")?;

    let status: SharedStatus = Arc::new(Mutex::new(Status::Waiting));

    let tls_config = certs
        .server_config()
        .context("Failed to build the TLS server config")?;

    // Bind before advertising and before reporting success. Then a port clash is
    // shown to the user as an error, and not as a log line after the window
    // already says "listening", and nothing is advertised that cannot be reached.
    //
    // `SignalingServer::bind` makes `[::]` accept IPv4 also. This matters because mDNS
    // advertises all interface addresses, IPv6 also. If we bind only IPv4, we
    // publish addresses on which nothing is listening. Hosts with IPv6 disabled
    // fall back to `0.0.0.0`.
    let mut server = runtime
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
        .context(BIND_FAILED)?;

    if let Some(addr) = server.local_addr() {
        info!(%addr, "Signaling socket bound");
    }

    // Advertise only once the port is ours. A second receiver started on a
    // busy port used to register over mDNS, fail to bind, and unregister at
    // once: senders saw a receiver come and go, and the log filled with the
    // mDNS library's errors. The fingerprint in the TXT record must match the
    // certificate which the signaling server presents.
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
    let undiscoverable = advertiser.is_none().then(|| NOT_LISTED.to_string());
    if let Some(reason) = &undiscoverable {
        set_status(
            &status,
            Status::Failed {
                reason: reason.clone(),
            },
        );
    }

    let (incoming_tx, incoming_rx) = mpsc::channel::<IncomingMessage>(32);
    let (commands_tx, commands_rx) = mpsc::unbounded_channel::<Command>();

    let feed = server.stream_feed();
    let server_status = Arc::clone(&status);
    runtime.spawn(async move {
        if let Err(e) = server.run(incoming_tx).await {
            error!("{SERVER_STOPPED}: {e}");
            set_status(
                &server_status,
                Status::Failed {
                    reason: format!("{SERVER_STOPPED}: {e}"),
                },
            );
        }
    });

    let tiles = SharedTiles::default();
    let paired = PairedStore::new(data_dir.join(PAIRED_FILE));
    let security = Security {
        paired: paired.clone(),
        fingerprint: certs.fingerprint().to_string(),
    };

    let loop_tiles = Arc::clone(&tiles);
    let loop_config = config.clone();
    let loop_status = Arc::clone(&status);
    let files = SharedFiles::default();
    let loop_files = Arc::clone(&files);
    let reach = reach::ReachControl::new(feed, config.max_screens, Arc::clone(&tiles));
    let loop_reach = reach.shared();
    let clipboard = SharedClipboardView::default();
    let loop_clipboard = Arc::clone(&clipboard);
    let phone = SharedPhoneView::default();
    let loop_phone = Arc::clone(&phone);
    let apple = crate::airplay_rx::AppleScreen::default();
    let loop_apple = apple.clone();
    let has_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let loop_has_pending = Arc::clone(&has_pending);
    let version_refused = VersionRefused::default();
    let loop_version_refused = Arc::clone(&version_refused);
    runtime.spawn(async move {
        let mut session = SessionLoop::new(loop_config, loop_status, undiscoverable, security);
        session.apple = loop_apple;
        session.has_pending = loop_has_pending;
        session.version_refused = loop_version_refused;
        session.tiles = loop_tiles;
        session.files.view = loop_files;
        session.reach = loop_reach;
        session.clipboard.view = loop_clipboard;
        session.phone.set_view(loop_phone);
        install(&mut session);
        session.run(incoming_rx, commands_rx).await;
    });

    info!(port = config.port, "Discovery and signaling started");

    Ok(NetHandle {
        _runtime: runtime,
        _advertiser: advertiser,
        status,
        tiles,
        commands: commands_tx,
        paired,
        files,
        reach,
        clipboard,
        phone,
        apple,
        has_pending,
        version_refused,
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
    /// Where it came from, for the cooldown after a refusal.
    peer_ip: IpAddr,
    /// It came through a relay. Never decided by the address.
    via_relay: bool,
    display_name: String,
    framerate: u32,
    audio: bool,
    sender_id: String,
    /// Sender says it has a remembered secret for us.
    paired: bool,
    /// It asked for a session with data channels only. Shown on the prompt
    /// and enforced on its offer.
    files_only: bool,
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
    frame: SharedFrame,
    connected: bool,
    /// It came through a relay (Reach).
    via_relay: bool,
    /// Let in to send files only. An offer with a picture or sound on this
    /// session is refused: the person was asked about files, not a screen.
    files_only: bool,
    /// Reach only: when to give up on reaching the sender directly. `None` once the
    /// media link was up.
    direct_by: Option<std::time::Instant>,
    /// When the media link dropped, if it has and has not come back. A short blip
    /// is waited out; see `LINK_GRACE`.
    disconnected_since: Option<std::time::Instant>,
}

/// How long a dropped media link may take to come back before the tile is ended.
const LINK_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// GStreamer part of an accepted session.
struct Media {
    pipeline: ReceiverPipeline,
    peer: WebRtcPeer,
    /// Decides the `BitrateHint`s sent to this sender.
    bitrate: openplay_pipeline::BitrateController,
    /// The offer had no video line. See [`Tile::audio_only`].
    audio_only: bool,
}

/// A WebRTC event, tagged with the session it belongs to.
type SessionEvent = (ConnectionId, WebRtcEvent);

/// Keeps all session state and handles one message at a time.
struct SessionLoop {
    config: AppConfig,
    status: SharedStatus,
    pending: HashMap<ConnectionId, Pending>,
    /// In joining order, which is also the order on screen.
    active: Vec<Active>,
    /// Reason for not being discoverable, if any. Startup reports it only once. If
    /// we do not keep it, the window goes back to `Waiting` after the first session
    /// and claims the receiver is discoverable when it never was.
    undiscoverable: Option<String>,
    security: Security,
    tiles: SharedTiles,
    /// Connections which have raised their one prompt, while they live. See `gate.rs`.
    prompted: HashMap<ConnectionId, ConnectionHandle>,
    /// Sources which were refused lately. See `gate.rs`.
    cooldowns: HashMap<IpAddr, Cooldown>,
    /// Quick Send: who may send files, and the transfer. See `files.rs`.
    files: files::FilesHub,
    /// Reach: the STUN server, and which casts came through a relay.
    reach: reach::SharedReach,
    /// Shared Clipboard: who clipboards are shared with. See `clipboard.rs`.
    clipboard: clipboard::ClipboardHub,
    /// Touch control, Camera Link, Notice Sync and Pick Up. See `abilities.rs`.
    phone: abilities::PhoneHub,
    /// Data channels the accept rule let through, tagged with their session.
    /// The sending end is cloned into each session's forwarding task.
    channels_tx: mpsc::UnboundedSender<(ConnectionId, OpenedChannel)>,
    channels_rx: Option<mpsc::UnboundedReceiver<(ConnectionId, OpenedChannel)>>,
    /// An Apple device's prompt, code or cast: while one is up, a sender gets
    /// `Busy`. See `gate.rs` and `crate::airplay_rx`.
    apple: crate::airplay_rx::AppleScreen,
    /// `pending` is not empty, for the Apple side (`sync_pending`).
    has_pending: Arc<std::sync::atomic::AtomicBool>,
    /// When a sender with another protocol version was last refused. See `gate.rs`.
    version_refused: VersionRefused,
}

/// A source which was turned down by the user or failed the code. Its requests
/// get `Busy` without a prompt until `until`. It only ever refuses.
struct Cooldown {
    until: std::time::Instant,
    /// Length of the last wait. The next one is twice as long.
    delay: std::time::Duration,
    /// Last refusal. After a quiet spell the entry is forgotten.
    last: std::time::Instant,
}

/// Test hooks for `examples/receiver_probe` only (feature `probe`, in no
/// release build): the real receiver, its gate and its hubs, with fakes in
/// place of the RemoteDesktop portal, the v4l2loopback device and the
/// desktop's notifications, so a test can see what a phone sent through the
/// receiver's own rules. Nothing here lets a device in: Allow, the code and
/// each ability's question are the receiver's own.
#[cfg(feature = "probe")]
pub mod probe {
    use super::*;

    pub use super::notices::DesktopCall;
    pub use super::PhoneAsk;
    pub use openplay_abilities::platform::fake::FakeInputInjector;

    /// The virtual camera the probe supplies in place of a v4l2loopback device.
    pub type ProbeCamera = Box<dyn openplay_abilities::camera_link::VirtualCamera + Send>;

    /// What stands in for the system services.
    pub struct Fakes {
        /// Gets every input event the host plays.
        pub input: Arc<FakeInputInjector>,
        /// Every notice shown and taken down.
        pub desktop: Arc<Mutex<Vec<DesktopCall>>>,
        /// Called when Camera Link looks for a device.
        pub camera: Arc<dyn Fn() -> Option<ProbeCamera> + Send + Sync>,
    }

    /// [`start`](super::start) with [`Fakes`].
    pub fn start_with_fakes(config: &AppConfig, fakes: Fakes) -> Result<NetHandle> {
        super::start_inner(config, move |session| {
            session.phone.input.backend = input::Backend::Fake(fakes.input, true);
            session.phone.notices.desktop = notices::Desktop::Fake(fakes.desktop);
            let find = fakes.camera;
            session.phone.camera.find = Arc::new(move || find().map(camera::AnyCamera));
        })
    }
}

mod abilities;
mod camera;
mod clipboard;
mod files;
mod gate;
mod input;
mod link;
mod notices;
mod reach;
mod session;

#[allow(unused_imports)] // The window reads them through `PhoneView`.
pub use abilities::{
    CameraShown, InputShown, LinkPeer, LinkShown, NoticesPeer, PhoneAsk, PhoneView, SharedPhoneView,
};
pub use clipboard::{ArrivedText, ClipboardAsk, ClipboardPeer, ClipboardView, SharedClipboardView};
pub use files::{FilesAsk, FilesView, SharedFiles, TransferStage, TransferView};
use openplay_pipeline::OpenedChannel;
pub(crate) use reach::{no_way_found, NO_DIRECT};
pub use reach::{ReachSettings, ReachView};
#[cfg(test)]
mod tests;

fn idle_status(undiscoverable: Option<&str>) -> Status {
    match undiscoverable {
        Some(reason) => Status::Failed {
            reason: reason.to_string(),
        },
        None => Status::Waiting,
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
