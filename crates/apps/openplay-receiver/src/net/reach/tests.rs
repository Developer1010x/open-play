//! The real relay, the real signaling server and the real session loop with its gates,
//! in one process on 127.0.0.1. Only the sender is written by hand here. This says
//! nothing about two networks.

use super::*;
use openplay_crypto::client_config_unpinned;
use openplay_relay::{RelayConfig, RelayHandle, RelayServer};
use openplay_signaling::SignalingClient;

/// Limit for every wait. Loopback needs milliseconds, this is for slow CI runners.
const STEP: Duration = Duration::from_secs(10);

const FAST: Timing = Timing {
    after_cast: Duration::from_millis(20),
    first: Duration::from_millis(100),
    max: Duration::from_millis(400),
    settle: Duration::from_secs(5),
    poll: Duration::from_millis(10),
};

async fn start_relay(change: impl FnOnce(&mut RelayConfig)) -> (SocketAddr, RelayHandle) {
    let mut config = RelayConfig {
        refusal_delay: Duration::from_millis(10),
        ..RelayConfig::default()
    };
    change(&mut config);
    let server = RelayServer::bind("127.0.0.1:0".parse().unwrap(), None, config)
        .await
        .unwrap();
    let (addr, handle) = (server.local_addr().unwrap(), server.handle());
    tokio::spawn(server.run(std::future::pending()));
    (addr, handle)
}

/// A receiver, with everything `start` sets up except mDNS and the fixed port.
struct Board {
    addr: SocketAddr,
    reach: ReachControl,
    status: SharedStatus,
    commands: mpsc::UnboundedSender<Command>,
}

impl Board {
    async fn start(timing: Timing, max_screens: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let certs = CertificateManager::load_or_generate(dir.path()).unwrap();
        let tls = certs.server_config().unwrap();
        let mut server = SignalingServer::bind("127.0.0.1:0".parse().unwrap(), tls)
            .await
            .unwrap();
        let addr = server.local_addr().unwrap();
        let tiles = SharedTiles::default();
        let mut reach = ReachControl::new(server.stream_feed(), max_screens, Arc::clone(&tiles));
        reach.timing = timing;
        let (incoming_tx, incoming_rx) = mpsc::channel(32);
        tokio::spawn(server.run(incoming_tx));

        let config = AppConfig {
            max_screens,
            ..AppConfig::default()
        };
        let status: SharedStatus = Arc::new(Mutex::new(Status::Waiting));
        let security = Security {
            paired: PairedStore::new(dir.path().join("paired.json")),
            fingerprint: certs.fingerprint().to_string(),
        };
        let mut session = SessionLoop::new(config, Arc::clone(&status), None, security);
        session.tiles = tiles;
        session.reach = reach.shared();
        let (commands, commands_rx) = mpsc::unbounded_channel();
        tokio::spawn(session.run(incoming_rx, commands_rx));
        Self {
            addr,
            reach,
            status,
            commands,
        }
    }

    fn turn_on(&self, relay: SocketAddr) {
        let settings = ReachSettings::parse(&format!("ws://{relay}"), "").unwrap();
        self.reach
            .turn_on(&tokio::runtime::Handle::current(), settings);
    }

    async fn wait_for<T>(&self, what: &str, mut look: impl FnMut(&Self) -> Option<T>) -> T {
        let waiting = async {
            loop {
                if let Some(found) = look(self) {
                    return found;
                }
                sleep(Duration::from_millis(2)).await;
            }
        };
        match timeout(STEP, waiting).await {
            Ok(found) => found,
            Err(_) => panic!("{what}: {:?}, {:?}", self.reach.view(), self.status()),
        }
    }

    fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    async fn id(&self) -> ReachId {
        self.wait_for("no ID", |board| match board.reach.view() {
            ReachView::Ready { id, .. } => Some(id),
            _ => None,
        })
        .await
    }

    /// Waits for the prompt. Returns who it is for, and if it says "via a relay".
    async fn prompt(&self) -> (ConnectionId, bool) {
        self.wait_for("no prompt", |board| match board.status() {
            Status::PendingConsent {
                connection,
                via_relay,
                ..
            } => Some((connection, via_relay)),
            _ => None,
        })
        .await
    }

    fn answer(&self, connection: ConnectionId, accept: bool) {
        let decision = Decision {
            connection,
            accept,
            remember: false,
        };
        self.commands.send(Command::Decide(decision)).unwrap();
    }

    async fn code(&self) -> String {
        self.wait_for("no code", |board| match board.status() {
            Status::ShowingCode { code, .. } => Some(code),
            _ => None,
        })
        .await
    }

    /// How long the pause now on screen still is.
    async fn pause(&self) -> Duration {
        self.wait_for("no pause", |board| match board.reach.view() {
            ReachView::Pause { until, .. } => Some(until.saturating_duration_since(Instant::now())),
            _ => None,
        })
        .await
    }
}

struct Sender {
    to: mpsc::Sender<SignalingMessage>,
    from: mpsc::Receiver<SignalingMessage>,
    fingerprint: String,
}

impl Sender {
    async fn through(relay: SocketAddr, id: &ReachId) -> Self {
        let client = ReachClient::new(format!("ws://{relay}").parse().unwrap()).unwrap();
        let pipe = client.connect(id).await.expect("use the ID");
        let (tls, seen) = client_config_unpinned().unwrap();
        let (to, from) = SignalingClient::connect_over(pipe, tls).await.unwrap();
        let fingerprint = seen.lock().unwrap().clone().unwrap();
        let sender = Self {
            to,
            from,
            fingerprint,
        };
        sender.ask().await;
        sender
    }

    async fn ask(&self) {
        let request = SignalingMessage::SessionRequest {
            sender_id: "far".into(),
            display_name: "Far away".into(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        };
        self.to.send(request).await.unwrap();
    }

    /// The next message, or `None` when the receiver closed the connection.
    async fn next(&mut self) -> Option<SignalingMessage> {
        timeout(STEP, self.from.recv()).await.expect("no message")
    }

    /// Types `code`, once the receiver asks for it.
    async fn type_code(&mut self, code: &str) {
        let Some(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = self.next().await
        else {
            panic!("expected to be asked for the code");
        };
        let (exchange, message) = CodeExchange::start(Side::Sender, code, &self.fingerprint);
        let key = exchange.finish(&receiver_pub_ecdh).unwrap();
        let answer = SignalingMessage::PairingResponse {
            sender_pub_ecdh: message,
            pin_proof: key.proof(Side::Sender),
        };
        self.to.send(answer).await.unwrap();
    }

    async fn expect_refusal(&mut self, wanted: RejectReason) {
        match self.next().await {
            Some(SignalingMessage::SessionReject { reason, .. }) => assert_eq!(reason, wanted),
            other => panic!("expected {wanted:?}, got {other:?}"),
        }
        assert!(self.next().await.is_none(), "the connection stays open");
    }
}

/// Lets a sender in, with Allow and the right code.
async fn let_in(board: &Board, relay: SocketAddr) -> Sender {
    let mut sender = Sender::through(relay, &board.id().await).await;
    let (connection, via_relay) = board.prompt().await;
    assert!(via_relay, "the prompt must say that this came over a relay");
    assert!(
        sender.from.try_recv().is_err(),
        "nothing is sent before Allow"
    );
    board.answer(connection, true);
    let code = board.code().await;
    sender.type_code(&code).await;
    assert!(matches!(
        sender.next().await,
        Some(SignalingMessage::PairingConfirm { .. })
    ));
    assert!(matches!(
        sender.next().await,
        Some(SignalingMessage::SessionAccept { .. })
    ));
    sender
}

#[tokio::test]
async fn a_relayed_sender_needs_allow_and_the_code_and_the_next_one_gets_a_new_id() {
    let (relay, _handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 4).await;
    assert_eq!(board.reach.view(), ReachView::Off, "off until turned on");
    board.turn_on(relay);
    let first = board.id().await;
    let _sender = let_in(&board, relay).await;
    assert!(board.reach.has_cast());
    let second = board.id().await;
    assert_ne!(first, second);
}

/// One guess for each Allow, also through a relay.
#[tokio::test]
async fn a_wrong_code_ends_the_request_and_the_id_is_used_up() {
    let (relay, _handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 4).await;
    board.turn_on(relay);
    let id = board.id().await;
    let mut sender = Sender::through(relay, &id).await;
    let (connection, _) = board.prompt().await;
    board.answer(connection, true);
    let code = board.code().await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    sender.type_code(wrong).await;
    sender.expect_refusal(RejectReason::WrongCode).await;
    assert_eq!(board.status(), Status::Waiting);
    assert!(!board.reach.has_cast());

    let client = ReachClient::new(format!("ws://{relay}").parse().unwrap()).unwrap();
    let again = client.connect(&id).await;
    assert!(matches!(again, Err(ReachError::UnknownId)), "{again:?}");
}

/// Else a relay which hands out our ID could bring the prompt back after every Deny.
#[tokio::test]
async fn each_refusal_makes_the_wait_for_a_new_id_longer() {
    let (relay, handle) = start_relay(|_| {}).await;
    // Long enough to look at, and no prompt can follow while we do.
    let slow = Timing {
        first: Duration::from_millis(400),
        max: Duration::from_millis(1200),
        ..FAST
    };
    let board = Board::start(slow, 4).await;
    board.turn_on(relay);
    let mut pauses = Vec::new();
    for _ in 0..2 {
        let mut sender = Sender::through(relay, &board.id().await).await;
        let (connection, _) = board.prompt().await;
        board.answer(connection, false);
        sender.expect_refusal(RejectReason::Denied).await;
        pauses.push(board.pause().await);
        assert_eq!(handle.stats().parked, 0, "no ID during the wait");
        assert_eq!(board.status(), Status::Waiting, "and so no prompt");
    }
    // Upper bounds hold always. The second is above the first wait's whole length.
    assert!(pauses[0] <= slow.first, "{pauses:?}");
    assert!(pauses[1] > slow.first, "{pauses:?}");
}

#[test]
fn the_wait_doubles_up_to_a_limit_and_starts_again_after_a_cast() {
    let mut backoff = Backoff::default();
    let waits: Vec<u64> = (0..6).map(|_| backoff.next(&TIMING).as_secs()).collect();
    assert_eq!(waits, [10, 20, 40, 80, 120, 120]);
    backoff.0 = u32::MAX;
    assert_eq!(backoff.next(&TIMING), TIMING.max);
    backoff.reset();
    assert_eq!(backoff.next(&TIMING), TIMING.first);
}

#[tokio::test]
async fn turning_off_gives_up_the_id_and_leaves_the_running_cast() {
    let (relay, handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 4).await;
    board.turn_on(relay);
    let mut sender = let_in(&board, relay).await;
    let id = board.id().await;
    assert_eq!(handle.stats().parked, 1);

    board.reach.turn_off();
    assert_eq!(board.reach.view(), ReachView::Off);
    board
        .wait_for("still parked", |_| {
            (handle.stats().parked == 0).then_some(())
        })
        .await;
    let client = ReachClient::new(format!("ws://{relay}").parse().unwrap()).unwrap();
    assert!(client.connect(&id).await.is_err(), "the ID still works");

    assert!(board.reach.has_cast());
    let ping = SignalingMessage::Ping { timestamp_ms: 5 };
    sender.to.send(ping).await.unwrap();
    assert!(matches!(
        sender.next().await,
        Some(SignalingMessage::Pong {
            timestamp_ms: 5,
            ..
        })
    ));
}

#[tokio::test]
async fn an_expired_id_is_replaced() {
    let (relay, _handle) = start_relay(|c| c.id_ttl = Duration::from_millis(200)).await;
    let board = Board::start(FAST, 4).await;
    board.turn_on(relay);
    let first = board.id().await;
    board
        .wait_for("the old ID stays", |board| match board.reach.view() {
            ReachView::Ready { id, .. } if id != first => Some(()),
            _ => None,
        })
        .await;
}

#[tokio::test]
async fn a_full_screen_shows_no_id_till_there_is_room() {
    let (relay, handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 1).await;
    board.turn_on(relay);
    let sender = let_in(&board, relay).await;
    board
        .wait_for("not full", |board| {
            (board.reach.view() == ReachView::Full).then_some(())
        })
        .await;
    assert_eq!(handle.stats().parked, 0);
    let end = SignalingMessage::SessionEnd {
        reason: SessionEndReason::UserStopped,
    };
    sender.to.send(end).await.unwrap();
    board.id().await;
}

#[tokio::test]
async fn a_relay_which_is_not_there_is_told_and_tried_again() {
    let board = Board::start(FAST, 4).await;
    // Nothing listens on loopback port 1.
    board.turn_on(SocketAddr::from(([127, 0, 0, 1], 1)));
    let pause = |board: &Board| match board.reach.view() {
        ReachView::Pause { why, until } => Some((why, until)),
        _ => None,
    };
    let (why, first) = board.wait_for("no reason", pause).await;
    assert!(why.contains("Could not reach the relay"), "{why}");
    // "Connecting" is too short to see, but a second pause means a second try.
    board
        .wait_for("it gave up", |board| {
            pause(board).filter(|(_, until)| *until != first)
        })
        .await;
}

#[tokio::test]
async fn a_sender_on_this_network_is_not_marked_as_relayed() {
    let board = Board::start(FAST, 4).await;
    let (tls, _) = client_config_unpinned().unwrap();
    let url = format!("wss://{}", board.addr).parse().unwrap();
    let (to, from) = SignalingClient::new(url, tls).connect().await.unwrap();
    let sender = Sender {
        to,
        from,
        fingerprint: String::new(),
    };
    sender.ask().await;
    assert!(!board.prompt().await.1);
}

#[test]
fn what_is_typed_is_checked() {
    assert!(ReachSettings::parse("", "").is_err());
    assert!(ReachSettings::parse("ws://relay.example.org", "").is_err());
    assert!(ReachSettings::parse("relay.example.org", "turn://x").is_err());
    let none = ReachSettings::parse("relay.example.org", "").unwrap();
    assert_eq!(none.stun, None);
    let some = ReachSettings::parse("relay.example.org", "stun.example.org").unwrap();
    assert_eq!(some.stun.as_deref(), Some("stun://stun.example.org:3478"));
}

/// Looks at the real element: a STUN server learns that a cast is starting, so a cast
/// on this network must never have one, even with Reach on and a server set.
#[tokio::test]
async fn only_a_relayed_session_gets_the_stun_server() {
    use gstreamer::prelude::ObjectExt;
    openplay_pipeline::init().unwrap();
    const STUN: &str = "stun://127.0.0.1:9";
    const OFFER: &str = "v=0\r\no=- 1 0 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n";

    for via_relay in [false, true] {
        let security = Security {
            paired: PairedStore::new(std::env::temp_dir().join(pairing::random_hex())),
            fingerprint: "aabb".into(),
        };
        let status = Arc::new(Mutex::new(Status::Waiting));
        let mut session = SessionLoop::new(AppConfig::default(), status, None, security);
        session.reach.set_on(true, Some(STUN.to_string()));
        let id = ConnectionId::for_test(1);
        let (reply, _rx) = ConnectionHandle::for_test(id, 8);
        // A LAN host can take an address in the relay's block: it changes nothing.
        session.handle_session_request(
            id,
            "[100::1]:0".parse().unwrap(),
            via_relay,
            reply,
            "Someone".into(),
            PROTOCOL_VERSION,
            Capabilities::default(),
            "sender".into(),
            false,
            false,
        );
        let pending = session.pending.remove(&id).expect("a pending request");
        session.admit(id, pending);
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        session.handle_offer(id, OFFER, &webrtc_tx);

        let active = &session.active[0];
        assert_eq!(active.direct_by.is_some(), via_relay);
        let bin = active
            .media
            .as_ref()
            .expect("a pipeline")
            .pipeline
            .webrtcbin();
        let used = bin.property::<Option<String>>("stun-server");
        assert_eq!(used.as_deref(), via_relay.then_some(STUN));
    }
}

/// The advice about a VPN is only for a missing way, not for a broken decoder, and not
/// for a cast on this network.
#[tokio::test]
async fn the_vpn_advice_is_shown_only_when_no_way_was_found() {
    const NO_WAY: &str = "Peer connection failed";
    const BROKEN: &str = "Media pipeline error: no decoder";
    for (via_relay, reason, shown) in [
        (true, NO_WAY, NO_DIRECT),
        (true, BROKEN, BROKEN),
        (false, NO_WAY, NO_WAY),
    ] {
        let (mut session, status, _rx) = with_cast(via_relay);
        let id = session.active[0].connection;
        session.handle_webrtc_event(id, WebRtcEvent::Failed(reason.to_string()));
        assert!(session.active.is_empty());
        let reason = shown.to_string();
        assert_eq!(*status.lock().unwrap(), Status::Failed { reason });
    }
}

/// A session loop with one sender let in, whose video is not connected yet.
fn with_cast(via_relay: bool) -> (SessionLoop, SharedStatus, mpsc::Receiver<SignalingMessage>) {
    let status = SharedStatus::new(Mutex::new(Status::Waiting));
    let security = Security {
        paired: PairedStore::new(std::env::temp_dir().join(pairing::random_hex())),
        fingerprint: "aabb".into(),
    };
    let config = AppConfig::default();
    let mut session = SessionLoop::new(config, Arc::clone(&status), None, security);
    let id = ConnectionId::for_test(1);
    let (reply, rx) = ConnectionHandle::for_test(id, 8);
    session.active.push(Active {
        connection: id,
        reply,
        display_name: "Far away".into(),
        media: None,
        frame: SharedFrame::default(),
        connected: false,
        via_relay,
        files_only: false,
        direct_by: via_relay.then(|| Instant::now() + STEP),
        disconnected_since: None,
    });
    (session, status, rx)
}

/// ICE can go on for ever without finding a way.
#[tokio::test]
async fn a_relayed_session_which_finds_no_direct_way_is_ended_with_the_reason() {
    let (mut session, status, mut rx) = with_cast(true);
    session.drop_dead_connections();
    assert_eq!(session.active.len(), 1, "still in time");

    session.active[0].direct_by = Some(Instant::now());
    session.drop_dead_connections();
    assert!(session.active.is_empty());
    let shown = status.lock().unwrap().clone();
    assert_eq!(
        shown,
        Status::Failed {
            reason: NO_DIRECT.to_string()
        }
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::SessionEnd {
            reason: SessionEndReason::Error
        })
    ));
}

/// M2. The STUN server must not outlive Reach.
#[tokio::test]
async fn turning_off_forgets_the_stun_server() {
    let (relay, _handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 4).await;
    let settings = ReachSettings::parse(&format!("ws://{relay}"), "stun.example.org").unwrap();
    board
        .reach
        .turn_on(&tokio::runtime::Handle::current(), settings);
    assert!(board.reach.shared().stun_for(true).is_some());
    board.reach.turn_off();
    assert_eq!(board.reach.shared().stun_for(true), None);
}

/// L2. The name checks run for a relayed connection as for any other.
#[tokio::test]
async fn a_hostile_name_through_the_relay_never_reaches_the_prompt() {
    let (relay, _handle) = start_relay(|_| {}).await;
    let board = Board::start(FAST, 4).await;
    board.turn_on(relay);
    let client = ReachClient::new(format!("ws://{relay}").parse().unwrap()).unwrap();
    let pipe = client.connect(&board.id().await).await.unwrap();
    let (tls, _) = client_config_unpinned().unwrap();
    let (to, _from) = SignalingClient::connect_over(pipe, tls).await.unwrap();
    let request = |name: &str| SignalingMessage::SessionRequest {
        sender_id: "far".into(),
        display_name: name.into(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    to.send(request("Your\u{202E}IT desk")).await.unwrap();
    to.send(request("Plain")).await.unwrap();
    let name = board
        .wait_for("no prompt", |board| match board.status() {
            Status::PendingConsent { sender_name, .. } => Some(sender_name),
            _ => None,
        })
        .await;
    assert_eq!(name, "Plain", "the hostile request must be dropped");
}

/// Through the real `NetHandle::reach_off`, which sets the flag and then sends the
/// command, with a relayed sender at the code.
#[test]
fn reach_off_through_the_net_handle_refuses_a_sender_at_the_code() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (relay, board, mut sender, code) = runtime.block_on(async {
        let (relay, _handle) = start_relay(|_| {}).await;
        let board = Board::start(FAST, 4).await;
        board.turn_on(relay);
        let sender = Sender::through(relay, &board.id().await).await;
        let (connection, _) = board.prompt().await;
        board.answer(connection, true);
        let code = board.code().await;
        (relay, board, sender, code)
    });
    let Board {
        reach,
        status,
        commands,
        ..
    } = board;
    let net = NetHandle {
        _runtime: runtime,
        _advertiser: None,
        status: Arc::clone(&status),
        tiles: SharedTiles::default(),
        commands,
        paired: PairedStore::new(std::env::temp_dir().join(pairing::random_hex())),
        files: SharedFiles::default(),
        reach,
        clipboard: SharedClipboardView::default(),
        phone: SharedPhoneView::default(),
        apple: Default::default(),
        has_pending: Default::default(),
        version_refused: Default::default(),
    };

    net.reach_off();
    assert_eq!(net.reach(), ReachView::Off);
    net._runtime.block_on(async {
        sender.type_code(&code).await;
        sender.expect_refusal(RejectReason::Denied).await;
    });
    assert_eq!(*status.lock().unwrap(), Status::Waiting);
    assert!(!net.has_relayed_cast());
    let _ = relay;
}

/// `fixtures/reach/backoff.json`: the waits between two Reach IDs (`TIMING` and
/// `Backoff`), for the Android port (`ReachBackoffFixturesTest` in core-reach).
#[test]
fn reach_backoff_fixtures() {
    let ms = |d: Duration| d.as_millis() as u64;
    let mut backoff = Backoff::default();
    let mut steps = Vec::new();
    for _ in 0..8 {
        steps.push(serde_json::json!({ "do": "refused", "wait_ms": ms(backoff.next(&TIMING)) }));
    }
    backoff.reset();
    steps.push(serde_json::json!({ "do": "let_in", "wait_ms": ms(TIMING.after_cast) }));
    for _ in 0..2 {
        steps.push(serde_json::json!({ "do": "refused", "wait_ms": ms(backoff.next(&TIMING)) }));
    }
    // A shift past the top must not wrap round to a short wait.
    backoff.0 = u32::MAX;
    let saturated = ms(backoff.next(&TIMING));
    let fresh = serde_json::json!({
        "about": "The receiver's waits between two Reach IDs (net/reach.rs). `refused` is a sender that was refused or left, or a fault: the wait before the next ID, doubling from `first_ms` up to `max_ms`. `let_in` is a sender let in: the wait is `after_cast_ms` and the doubling starts again. An ID that expires after at least `first_ms` with nobody using it also starts the doubling again, with no wait. `settle_ms` is how long a handed-over sender's question may stay open before the next ID; `poll_ms` how often to look. `after_u32_max_refusals_ms` is the wait after more refusals than a u32 counts.",
        "after_cast_ms": ms(TIMING.after_cast),
        "first_ms": ms(TIMING.first),
        "max_ms": ms(TIMING.max),
        "settle_ms": ms(TIMING.settle),
        "poll_ms": ms(TIMING.poll),
        "steps": steps,
        "after_u32_max_refusals_ms": saturated,
    });

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/reach/backoff.json");
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .expect("fixtures/reach/backoff.json missing or unreadable; write it with OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures");
    assert_eq!(
        saved, fresh,
        "the waits between Reach IDs changed: OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures, then change android/core-reach's ReachBackoff to match"
    );
}
