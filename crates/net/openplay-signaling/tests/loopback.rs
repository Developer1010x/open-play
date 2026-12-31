//! End-to-end check that `SignalingServer` and `SignalingClient` can talk to each
//! other, in one process, over a loopback TLS WebSocket.
//!
//! It covers the full transport (certificate generation, rustls handshake with a
//! pinned fingerprint, WebSocket upgrade, JSON framing, message validation and
//! both channel pairs) without a second machine, so CI catches regressions in the
//! OpenPlay signaling path.

use futures_util::{SinkExt, StreamExt};
use openplay_crypto::{client_config_pinned, CertificateManager};
use openplay_protocol::{
    AbilityAction, AbilityDenyReason, AbilityMessage, Capabilities, NegotiatedParams, Resolution,
    SessionEndReason, SignalingMessage, MAX_ABILITY_KIND_BYTES, MAX_NAME_CHARS,
};
use openplay_signaling::{
    ConnectionHandle, ConnectionId, IncomingMessage, SignalingClient, SignalingError,
    SignalingServer,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use url::Url;

/// All awaits in this file are limited by this. Loopback needs only milliseconds.
/// Five seconds is just to cover a slow CI runner. A hang then fails the test and
/// names the hop it was waiting for, instead of blocking the suite.
const STEP: Duration = Duration::from_secs(5);

/// Same as `openplay_common::PROTOCOL_VERSION`. Hardcoded so that this test does
/// not pull `openplay-common` into the signaling crate.
const PROTOCOL_VERSION: u32 = 3;

type ServerInbox = mpsc::Receiver<IncomingMessage>;
type ServerTask = JoinHandle<anyhow::Result<()>>;

/// Starts a server on a port given by the OS and returns the real address.
///
/// We bind before spawning, which makes this deterministic: the port is known and
/// the socket is already listening when this returns. No reserve-and-race and no
/// polling for readiness.
async fn start_server(certs: &CertificateManager) -> (SocketAddr, ServerInbox, ServerTask) {
    let tls_config = certs
        .server_config()
        .expect("build a rustls ServerConfig from the generated certificate");

    let server = SignalingServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), tls_config)
        .await
        .expect("bind an ephemeral loopback port");
    let addr = server.local_addr().expect("read back the bound port");

    let (inbox_tx, inbox) = mpsc::channel::<IncomingMessage>(32);
    let task = tokio::spawn(async move { server.run(inbox_tx).await });

    (addr, inbox, task)
}

/// Closes the inbox, which is the documented way to shut down, and checks that
/// `run` really returns because of it.
async fn shutdown(inbox: ServerInbox, task: ServerTask) {
    drop(inbox);
    timeout(STEP, task)
        .await
        .expect("run() did not return after its inbox was dropped")
        .expect("the signaling server task panicked")
        .expect("run() should return Ok on a clean shutdown");
}

async fn connect_client(
    addr: SocketAddr,
    fingerprint: &str,
) -> anyhow::Result<(
    mpsc::Sender<SignalingMessage>,
    mpsc::Receiver<SignalingMessage>,
)> {
    let tls_config = client_config_pinned(fingerprint)?;
    let url = Url::parse(&format!("wss://{addr}")).expect("build the receiver URL");
    timeout(STEP, SignalingClient::new(url, tls_config).connect())
        .await
        .expect("timed out during the TLS WebSocket handshake")
}

async fn send_from_sender(tx: &mpsc::Sender<SignalingMessage>, msg: SignalingMessage, what: &str) {
    match timeout(STEP, tx.send(msg)).await {
        Err(_) => panic!("timed out queueing {what} on the sender"),
        Ok(Err(_)) => panic!("the sender's channel closed before {what} could be queued"),
        Ok(Ok(())) => {}
    }
}

async fn recv_at_sender(rx: &mut mpsc::Receiver<SignalingMessage>, what: &str) -> SignalingMessage {
    match timeout(STEP, rx.recv()).await {
        Err(_) => panic!("timed out waiting for {what} at the sender"),
        Ok(None) => panic!("the sender's connection closed before {what} arrived"),
        Ok(Some(msg)) => msg,
    }
}

async fn recv_at_receiver(inbox: &mut ServerInbox, what: &str) -> IncomingMessage {
    match timeout(STEP, inbox.recv()).await {
        Err(_) => panic!("timed out waiting for {what} at the receiver"),
        Ok(None) => panic!("the receiver's inbox closed before {what} arrived"),
        Ok(Some(incoming)) => incoming,
    }
}

/// Checks the connection details which come with every inbound message, and pins
/// the connection id, so that a later hop cannot silently come from somewhere
/// else.
fn check_provenance(incoming: &IncomingMessage, expected: Option<ConnectionId>) -> ConnectionId {
    assert!(
        incoming.peer.ip().is_loopback(),
        "expected a loopback peer, got {}",
        incoming.peer
    );
    assert_eq!(
        incoming.connection,
        incoming.reply.id(),
        "the reply handle must belong to the connection the message came from"
    );
    assert!(
        incoming.reply.is_connected(),
        "the reply handle should be live while the sender is still connected"
    );
    if let Some(expected) = expected {
        assert_eq!(
            incoming.connection, expected,
            "every hop of one session must carry the same ConnectionId"
        );
    }
    incoming.connection
}

/// The receiver binds `[::]` and advertises its IPv4 addresses too, so a sender
/// must get in over both. Windows makes such a socket IPv6-only unless told
/// otherwise, and then every sender on an ordinary network is refused.
#[tokio::test]
async fn a_server_bound_to_all_addresses_accepts_ipv4_and_ipv6() {
    // A host without IPv6 takes the receiver's IPv4 fallback instead.
    if std::net::TcpListener::bind("[::1]:0").is_err() {
        eprintln!("skipped: this host has no IPv6");
        return;
    }

    let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
    let certs =
        CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");
    let tls_config = certs.server_config().expect("build the server config");

    let server = SignalingServer::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)), tls_config)
        .await
        .expect("bind all addresses");
    let port = server
        .local_addr()
        .expect("read back the bound port")
        .port();
    let (inbox_tx, inbox) = mpsc::channel::<IncomingMessage>(32);
    let task = tokio::spawn(async move { server.run(inbox_tx).await });

    for ip in [
        IpAddr::from(Ipv4Addr::LOCALHOST),
        IpAddr::from(Ipv6Addr::LOCALHOST),
    ] {
        let connected = connect_client(SocketAddr::new(ip, port), certs.fingerprint()).await;
        assert!(connected.is_ok(), "{ip} was refused: {:?}", connected.err());
    }

    shutdown(inbox, task).await;
}

/// Runs one full session over the real transport and checks every hop.
#[tokio::test]
async fn full_session_exchange_over_loopback_tls() {
    let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
    let certs =
        CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");
    let fingerprint = certs.fingerprint().to_string();

    let (addr, mut inbox, server_task) = start_server(&certs).await;

    let (to_receiver, mut from_receiver) = connect_client(addr, &fingerprint)
        .await
        .expect("the pinned TLS WebSocket handshake should succeed");

    // ── Hop 1: sender → receiver, SessionRequest ──
    send_from_sender(
        &to_receiver,
        SignalingMessage::SessionRequest {
            sender_id: "loopback-sender".to_string(),
            display_name: "Loopback Sender".to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities {
                max_resolution: Some(Resolution {
                    width: 1920,
                    height: 1080,
                }),
                ..Capabilities::default()
            },
            paired: false,
            files_only: false,
        },
        "SessionRequest",
    )
    .await;

    let incoming = recv_at_receiver(&mut inbox, "SessionRequest").await;
    let connection = check_provenance(&incoming, None);
    let reply = incoming.reply;
    match incoming.message {
        SignalingMessage::SessionRequest {
            sender_id,
            display_name,
            protocol_version,
            capabilities,
            paired,
            files_only: _,
        } => {
            assert!(!paired);
            assert_eq!(sender_id, "loopback-sender");
            assert_eq!(display_name, "Loopback Sender");
            assert_eq!(protocol_version, PROTOCOL_VERSION);
            assert!(
                capabilities.video_codecs.iter().any(|c| c == "h264"),
                "H.264 should survive the round trip: {:?}",
                capabilities.video_codecs
            );
            assert_eq!(
                capabilities.max_resolution,
                Some(Resolution {
                    width: 1920,
                    height: 1080
                })
            );
        }
        other => panic!("receiver expected SessionRequest, got {other:?}"),
    }

    // `ConnectionHandle::send` is synchronous and returns false instead of blocking,
    // so a dropped reply fails the test and does not hang it.
    assert!(
        reply.send(SignalingMessage::SessionAccept {
            receiver_id: "loopback-receiver".to_string(),
            negotiated: NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: None,
                max_bitrate_kbps: 8000,
                framerate: 60,
                screen: None,
            },
            data_channels: true,
        }),
        "the receiver could not queue SessionAccept"
    );

    match recv_at_sender(&mut from_receiver, "SessionAccept").await {
        SignalingMessage::SessionAccept {
            receiver_id,
            negotiated,
            data_channels,
        } => {
            assert!(data_channels);
            assert_eq!(receiver_id, "loopback-receiver");
            assert_eq!(negotiated.video_codec, "h264");
            assert_eq!(negotiated.audio_codec, None);
            assert_eq!(negotiated.max_bitrate_kbps, 8000);
            assert_eq!(negotiated.framerate, 60);
        }
        other => panic!("sender expected SessionAccept, got {other:?}"),
    }

    // A real offer, not a dummy one. CRLFs and an `=` on every line are exactly what
    // a naive framing or escaping bug would spoil.
    let offer_sdp = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n\
                     m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=rtpmap:96 H264/90000\r\n";
    send_from_sender(
        &to_receiver,
        SignalingMessage::SdpOffer {
            sdp: offer_sdp.to_string(),
        },
        "SdpOffer",
    )
    .await;

    let incoming = recv_at_receiver(&mut inbox, "SdpOffer").await;
    check_provenance(&incoming, Some(connection));
    match incoming.message {
        SignalingMessage::SdpOffer { sdp } => assert_eq!(sdp, offer_sdp),
        other => panic!("receiver expected SdpOffer, got {other:?}"),
    }

    // Sent using the handle kept from hop 1. A real receiver also replies to an
    // offer this way, after the pipeline has produced the answer.
    let answer_sdp = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n\
                      m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=rtpmap:96 H264/90000\r\n\
                      a=recvonly\r\n";
    assert!(
        reply.send(SignalingMessage::SdpAnswer {
            sdp: answer_sdp.to_string(),
        }),
        "the receiver could not queue SdpAnswer"
    );

    match recv_at_sender(&mut from_receiver, "SdpAnswer").await {
        SignalingMessage::SdpAnswer { sdp } => assert_eq!(sdp, answer_sdp),
        other => panic!("sender expected SdpAnswer, got {other:?}"),
    }

    // ── Hop 5: sender → receiver, IceCandidate ──
    send_from_sender(
        &to_receiver,
        SignalingMessage::IceCandidate {
            candidate: "candidate:1 1 UDP 2122252543 127.0.0.1 50000 typ host".to_string(),
            sdp_mid: Some("0".to_string()),
            sdp_mline_index: Some(0),
        },
        "IceCandidate (sender → receiver)",
    )
    .await;

    let incoming = recv_at_receiver(&mut inbox, "IceCandidate (sender → receiver)").await;
    check_provenance(&incoming, Some(connection));
    match incoming.message {
        SignalingMessage::IceCandidate {
            candidate,
            sdp_mid,
            sdp_mline_index,
        } => {
            assert!(candidate.starts_with("candidate:1 1 UDP"), "{candidate}");
            assert_eq!(sdp_mid.as_deref(), Some("0"));
            assert_eq!(sdp_mline_index, Some(0));
        }
        other => panic!("receiver expected IceCandidate, got {other:?}"),
    }

    // The `None` fields are important: serde sends them as JSON null, and a peer
    // which only ever saw `Some` would not catch a regression in that encoding.
    assert!(
        reply.send(SignalingMessage::IceCandidate {
            candidate: "candidate:2 1 UDP 2122252542 127.0.0.1 50001 typ host".to_string(),
            sdp_mid: None,
            sdp_mline_index: None,
        }),
        "the receiver could not queue its own IceCandidate"
    );

    match recv_at_sender(&mut from_receiver, "IceCandidate (receiver → sender)").await {
        SignalingMessage::IceCandidate {
            candidate,
            sdp_mid,
            sdp_mline_index,
        } => {
            assert!(candidate.starts_with("candidate:2 1 UDP"), "{candidate}");
            assert_eq!(sdp_mid, None);
            assert_eq!(sdp_mline_index, None);
        }
        other => panic!("sender expected IceCandidate, got {other:?}"),
    }

    // ── Hop 7: sender → receiver, SessionEnd ──
    send_from_sender(
        &to_receiver,
        SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        },
        "SessionEnd",
    )
    .await;

    let incoming = recv_at_receiver(&mut inbox, "SessionEnd").await;
    check_provenance(&incoming, Some(connection));
    match incoming.message {
        SignalingMessage::SessionEnd { reason } => {
            assert_eq!(reason, SessionEndReason::UserStopped);
        }
        other => panic!("receiver expected SessionEnd, got {other:?}"),
    }

    // Closing the inbox is the documented shutdown signal, check that it works.
    shutdown(inbox, server_task).await;
    drop(cert_dir);
}

/// Checks that `SignalingClient` really uses the pinned fingerprint and does not
/// just accept and ignore it. A client pinning another certificate must fail to
/// connect, and the same server must still accept the correct one.
#[tokio::test]
async fn a_client_pinning_the_wrong_certificate_is_refused() {
    let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
    let receiver_certs =
        CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");
    let impostor = CertificateManager::generate().expect("generate a second certificate");
    assert_ne!(receiver_certs.fingerprint(), impostor.fingerprint());

    let (addr, inbox, server_task) = start_server(&receiver_certs).await;

    let err = connect_client(addr, impostor.fingerprint())
        .await
        .expect_err("a mismatched pin must not produce a usable connection");

    match err.downcast_ref::<SignalingError>() {
        Some(SignalingError::Connection(msg)) => assert!(
            msg.contains("fingerprint mismatch"),
            "the pin should be what refused this, not something else: {msg}"
        ),
        _ => panic!("expected SignalingError::Connection, got: {err:?}"),
    }

    // The refusal above was due to the pin, not a dead listener.
    let (_tx, _rx) = connect_client(addr, receiver_certs.fingerprint())
        .await
        .expect("the correctly pinned client should still connect");

    shutdown(inbox, server_task).await;
    drop(cert_dir);
}

/// `SignalingMessage::validate` is called in the server's read loop, so a message
/// which breaks a documented limit never reaches the application.
///
/// We check this positively instead of waiting for nothing to happen. One TCP
/// connection delivers in order, so if the next `Ping` arrives first, then the
/// oversized `SessionRequest` was dropped.
#[tokio::test]
async fn the_server_drops_messages_that_fail_validation() {
    let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
    let certs =
        CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");

    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let (to_receiver, _from_receiver) = connect_client(addr, certs.fingerprint())
        .await
        .expect("the pinned TLS WebSocket handshake should succeed");

    send_from_sender(
        &to_receiver,
        SignalingMessage::SessionRequest {
            sender_id: "loopback-sender".to_string(),
            display_name: "n".repeat(MAX_NAME_CHARS + 1),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        },
        "an over-long SessionRequest",
    )
    .await;

    send_from_sender(
        &to_receiver,
        SignalingMessage::Ping { timestamp_ms: 42 },
        "Ping",
    )
    .await;

    let incoming = recv_at_receiver(&mut inbox, "Ping").await;
    match incoming.message {
        SignalingMessage::Ping { timestamp_ms } => assert_eq!(timestamp_ms, 42),
        other => panic!(
            "the over-long SessionRequest should have been dropped before the \
             application saw it, but the receiver got {other:?}"
        ),
    }

    shutdown(inbox, server_task).await;
    drop(cert_dir);
}

/// Protocol v3: ability messages cross the same TLS WebSocket as session
/// messages, in both directions, and a malformed one is dropped by validation
/// before the application sees it.
#[tokio::test]
async fn ability_messages_cross_signaling_both_ways() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let (to_receiver, mut from_receiver) = connect_client(addr, certs.fingerprint())
        .await
        .expect("the pinned TLS WebSocket handshake should succeed");

    send_from_sender(
        &to_receiver,
        SignalingMessage::SessionRequest {
            sender_id: "loopback-sender".to_string(),
            display_name: "Loopback Sender".to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        },
        "SessionRequest",
    )
    .await;
    let reply = recv_at_receiver(&mut inbox, "SessionRequest").await.reply;

    // A name that breaks the rule never reaches the application.
    let bad_kind = "x".repeat(MAX_ABILITY_KIND_BYTES + 1);
    for kind in ["Files", "my files", bad_kind.as_str()] {
        send_from_sender(
            &to_receiver,
            SignalingMessage::Ability(AbilityMessage::new(kind, AbilityAction::Request)),
            "a malformed ability request",
        )
        .await;
    }

    // Sender → receiver.
    let request = SignalingMessage::Ability(AbilityMessage::new("files", AbilityAction::Request));
    send_from_sender(&to_receiver, request.clone(), "ability request").await;
    assert_eq!(
        recv_at_receiver(&mut inbox, "ability request")
            .await
            .message,
        request,
        "the malformed requests should have been dropped, and this one delivered unchanged"
    );

    // Receiver → sender, every kind of answer.
    for action in [
        AbilityAction::Grant,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Busy,
        },
        AbilityAction::Stop,
    ] {
        let answer = SignalingMessage::Ability(AbilityMessage::new("files", action));
        assert!(reply.send(answer.clone()), "could not queue the answer");
        assert_eq!(
            recv_at_sender(&mut from_receiver, "ability answer").await,
            answer
        );
    }

    shutdown(inbox, server_task).await;
}

/// Starts a server with keepalive and idle timers short enough for testing.
async fn start_server_with_timers(
    certs: &CertificateManager,
    keepalive: Duration,
    idle: Duration,
) -> (SocketAddr, ServerInbox, ServerTask) {
    let tls_config = certs.server_config().expect("build a ServerConfig");
    let server = SignalingServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), tls_config)
        .await
        .expect("bind an ephemeral loopback port")
        .with_timers_for_test(keepalive, idle);
    let addr = server.local_addr().expect("read back the bound port");
    let (inbox_tx, inbox) = mpsc::channel::<IncomingMessage>(32);
    let task = tokio::spawn(async move { server.run(inbox_tx).await });
    (addr, inbox, task)
}

/// A sender with nothing to say is not dead.
///
/// Signaling is silent as long as media is flowing, so every good cast is in this
/// state. Earlier the idle timeout ended all of them.
#[tokio::test]
async fn a_silent_sender_outlives_the_idle_timeout() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let idle = Duration::from_millis(800);
    let (addr, mut inbox, server_task) =
        start_server_with_timers(&certs, Duration::from_millis(100), idle).await;
    let (to_receiver, _from_receiver) = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    tokio::time::sleep(idle * 3).await;

    send_from_sender(
        &to_receiver,
        SignalingMessage::Ping { timestamp_ms: 7 },
        "Ping after a long silence",
    )
    .await;
    recv_at_receiver(&mut inbox, "Ping after a long silence").await;
    shutdown(inbox, server_task).await;
}

/// It is the keepalive which keeps it open. Without it the timeout still applies.
#[tokio::test]
async fn a_connection_with_no_keepalive_is_closed_when_idle() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) =
        start_server_with_timers(&certs, STEP * 10, Duration::from_millis(300)).await;
    let (_to_receiver, mut from_receiver) = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    let closed = timeout(STEP, from_receiver.recv()).await;
    assert!(matches!(closed, Ok(None)), "expected a close: {closed:?}");
    shutdown(inbox, server_task).await;
}

/// A sender which is done must disconnect, and not stay on replying to pings.
#[tokio::test]
async fn dropping_the_client_closes_the_connection() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) =
        start_server_with_timers(&certs, Duration::from_millis(100), STEP * 10).await;
    let (to_receiver, from_receiver) = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");
    send_from_sender(
        &to_receiver,
        SignalingMessage::Ping { timestamp_ms: 1 },
        "Ping",
    )
    .await;
    let reply = recv_at_receiver(&mut inbox, "Ping").await.reply;
    assert!(reply.is_connected());

    drop((to_receiver, from_receiver));

    timeout(STEP, async {
        while reply.is_connected() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the receiver still thinks a finished sender is connected");
    shutdown(inbox, server_task).await;
}

/// Starts a server which `tune` has set up, for the limit tests.
async fn start_tuned_server(
    certs: &CertificateManager,
    tune: impl FnOnce(SignalingServer) -> SignalingServer,
) -> (SocketAddr, ServerInbox, ServerTask) {
    let tls_config = certs.server_config().expect("build a ServerConfig");
    let server = SignalingServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), tls_config)
        .await
        .expect("bind an ephemeral loopback port");
    let server = tune(server);
    let addr = server.local_addr().expect("read back the bound port");
    let (inbox_tx, inbox) = mpsc::channel::<IncomingMessage>(32);
    let task = tokio::spawn(async move { server.run(inbox_tx).await });
    (addr, inbox, task)
}

type Link = (
    mpsc::Sender<SignalingMessage>,
    mpsc::Receiver<SignalingMessage>,
);

/// Waits till the server closes the connection.
async fn assert_closed_by_server(link: &mut Link, why: &str) {
    let closed = timeout(STEP, link.1.recv()).await;
    assert!(matches!(closed, Ok(None)), "{why}: {closed:?}");
}

/// A connection over the limit for one address is taken and closed with
/// nothing said. The client tells that apart from a port where nothing
/// listens, so the sender can say something true about each.
#[tokio::test]
async fn a_connection_closed_during_the_handshake_is_told_apart_from_no_answer() {
    use openplay_signaling::SignalingError;

    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) =
        start_tuned_server(&certs, |s| s.with_limits_for_test(100, 1)).await;
    let kept = connect_client(addr, certs.fingerprint())
        .await
        .expect("the first connection from this address is taken");

    let over = connect_client(addr, certs.fingerprint())
        .await
        .expect_err("the second one is over the limit for this address");
    assert!(
        matches!(
            over.downcast_ref::<SignalingError>(),
            Some(SignalingError::ClosedEarly(_))
        ),
        "{over:?}"
    );

    // Nothing listens on loopback port 1: refused, which is not "closed early".
    let dead = SocketAddr::from(([127, 0, 0, 1], 1));
    let refused = connect_client(dead, certs.fingerprint())
        .await
        .expect_err("nothing listens there");
    assert!(
        matches!(
            refused.downcast_ref::<SignalingError>(),
            Some(SignalingError::Connection(_))
        ),
        "{refused:?}"
    );

    drop(kept);
    shutdown(inbox, server_task).await;
}

/// The total limit is the same code path as the 16 of the default. It is set lower
/// here, because loopback is one source address.
#[tokio::test]
async fn a_connection_over_the_total_limit_is_refused_and_slots_are_given_back() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) =
        start_tuned_server(&certs, |s| s.with_limits_for_test(4, 100)).await;

    let mut kept = Vec::new();
    for _ in 0..4 {
        kept.push(
            connect_client(addr, certs.fingerprint())
                .await
                .expect("connect"),
        );
    }
    assert!(
        connect_client(addr, certs.fingerprint()).await.is_err(),
        "the connection over the limit must be refused"
    );

    drop(kept.pop());
    timeout(STEP, async {
        loop {
            if connect_client(addr, certs.fingerprint()).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a slot was not given back after a connection ended");
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn one_address_may_hold_only_three_connections() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) = start_server(&certs).await;
    let mut kept = Vec::new();
    for _ in 0..3 {
        kept.push(
            connect_client(addr, certs.fingerprint())
                .await
                .expect("connect"),
        );
    }
    assert!(connect_client(addr, certs.fingerprint()).await.is_err());
    drop(kept);
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn a_message_over_64_kib_is_not_delivered_and_closes_the_connection() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let mut link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    send_from_sender(
        &link.0,
        SignalingMessage::SdpOffer {
            sdp: "a".repeat(70_000),
        },
        "an oversized SdpOffer",
    )
    .await;

    assert_closed_by_server(
        &mut link,
        "the oversized message should close the connection",
    )
    .await;
    assert!(inbox.try_recv().is_err(), "nothing may be delivered");
    shutdown(inbox, server_task).await;
}

/// Pongs do not count. Only a `SessionRequest` does.
#[tokio::test]
async fn a_connection_which_never_asks_for_a_session_is_dropped() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) = start_tuned_server(&certs, |s| {
        s.with_hello_deadline_for_test(Duration::from_millis(300))
            .with_timers_for_test(Duration::from_millis(50), STEP * 10)
    })
    .await;
    let mut link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    assert_closed_by_server(&mut link, "a silent peer should be dropped").await;
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn a_connection_which_asked_for_a_session_is_not_dropped_by_the_deadline() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_tuned_server(&certs, |s| {
        s.with_hello_deadline_for_test(Duration::from_millis(300))
            .with_timers_for_test(Duration::from_millis(50), STEP * 10)
    })
    .await;
    let link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");
    send_from_sender(
        &link.0,
        SignalingMessage::SessionRequest {
            sender_id: "s".to_string(),
            display_name: "Sender".to_string(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        },
        "SessionRequest",
    )
    .await;
    let reply = recv_at_receiver(&mut inbox, "SessionRequest").await.reply;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(reply.is_connected());
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn a_flood_of_messages_closes_the_connection() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let mut link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    let tx = link.0.clone();
    let flood = tokio::spawn(async move {
        for n in 0..500 {
            if tx
                .send(SignalingMessage::Ping { timestamp_ms: n })
                .await
                .is_err()
            {
                break;
            }
        }
    });
    // Keep the inbox empty, so that the server is never held up by it.
    let drain = tokio::spawn(async move { while inbox.recv().await.is_some() {} });

    assert_closed_by_server(&mut link, "a flood should close the connection").await;
    flood.abort();
    drain.abort();
    server_task.abort();
}

#[tokio::test]
async fn closing_the_handle_closes_the_socket_after_the_queued_message() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let mut link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");
    send_from_sender(&link.0, SignalingMessage::Ping { timestamp_ms: 1 }, "Ping").await;
    let reply = recv_at_receiver(&mut inbox, "Ping").await.reply;

    reply.send(SignalingMessage::SessionEnd {
        reason: openplay_protocol::SessionEndReason::UserStopped,
    });
    reply.close();

    assert!(matches!(
        recv_at_sender(&mut link.1, "the last message").await,
        SignalingMessage::SessionEnd { .. }
    ));
    assert_closed_by_server(&mut link, "close() should end the connection").await;
    shutdown(inbox, server_task).await;
}

type RawLink =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Connects without `SignalingClient`, which reads all the time. Here the test
/// decides when the sender reads.
async fn connect_raw(addr: SocketAddr, fingerprint: &str) -> RawLink {
    let tls_config = client_config_pinned(fingerprint).expect("build the pinned TLS config");
    let connecting = tokio_tungstenite::connect_async_tls_with_config(
        format!("wss://{addr}"),
        None,
        false,
        Some(tokio_tungstenite::Connector::Rustls(tls_config)),
    );
    let (link, _) = timeout(STEP, connecting)
        .await
        .expect("timed out during the TLS WebSocket handshake")
        .expect("connect");
    link
}

/// Sends a `Ping` message over a raw link and returns the handle to reply on.
async fn handle_for(link: &mut RawLink, inbox: &mut ServerInbox) -> ConnectionHandle {
    let ping = serde_json::to_string(&SignalingMessage::Ping { timestamp_ms: 1 }).expect("encode");
    link.send(Message::Text(ping)).await.expect("send the Ping");
    recv_at_receiver(inbox, "Ping").await.reply
}

/// The sender is busy when the receiver closes: it still sends something, and reads
/// later. If the server has dropped its socket by then, Windows resets the
/// connection and the sender loses the message which it had not read.
#[tokio::test]
async fn a_busy_sender_still_gets_the_last_message() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let mut link = connect_raw(addr, certs.fingerprint()).await;
    let reply = handle_for(&mut link, &mut inbox).await;

    reply.send(SignalingMessage::SessionEnd {
        reason: SessionEndReason::UserStopped,
    });
    reply.close();

    let pause = Duration::from_millis(100);
    tokio::time::sleep(pause).await;
    let _ = link.send(Message::Ping(Vec::new())).await;
    tokio::time::sleep(pause).await;

    match timeout(STEP, link.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => assert!(text.contains("session_end"), "{text}"),
        other => panic!("the last message was lost: {other:?}"),
    }
    shutdown(inbox, server_task).await;
}

/// Waiting for the sender to close must have an end, or a sender which never closes
/// keeps its connection slot.
#[tokio::test]
async fn a_sender_which_never_closes_is_dropped_after_close() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) =
        start_tuned_server(&certs, |s| s.with_limits_for_test(1, 100)).await;
    let mut link = connect_raw(addr, certs.fingerprint()).await;

    handle_for(&mut link, &mut inbox).await.close();

    timeout(STEP, async {
        while connect_client(addr, certs.fingerprint()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the slot was not given back");
    drop(link);
    shutdown(inbox, server_task).await;
}

// ---------------------------------------------------------------------------
// Abuse does not hurt the next legitimate connection.
// ---------------------------------------------------------------------------

/// A connection which gets one ping through to the inbox proves the server is
/// still serving: TLS, upgrade, framing, validation and delivery all worked.
async fn assert_serving(addr: SocketAddr, certs: &CertificateManager, inbox: &mut ServerInbox) {
    let link = connect_client(addr, certs.fingerprint())
        .await
        .expect("a legitimate connection must still be accepted");
    send_from_sender(
        &link.0,
        SignalingMessage::Ping {
            timestamp_ms: 424_242,
        },
        "a legitimate Ping",
    )
    .await;
    loop {
        let got = recv_at_receiver(inbox, "the legitimate Ping").await;
        if matches!(
            got.message,
            SignalingMessage::Ping {
                timestamp_ms: 424_242
            }
        ) {
            break;
        }
        // Anything else is left over from the abuse before it.
    }
}

#[tokio::test]
async fn a_legitimate_connection_works_after_a_flood() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, inbox, server_task) = start_server(&certs).await;
    let mut link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");

    // Drain while flooding, and hand the inbox back to keep using it.
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let drain = tokio::spawn(async move {
        let mut inbox = inbox;
        loop {
            tokio::select! {
                _ = &mut stop_rx => return inbox,
                _ = inbox.recv() => {}
            }
        }
    });
    let tx = link.0.clone();
    let flood = tokio::spawn(async move {
        for n in 0..500 {
            if tx
                .send(SignalingMessage::Ping { timestamp_ms: n })
                .await
                .is_err()
            {
                break;
            }
        }
    });
    assert_closed_by_server(&mut link, "a flood should close the connection").await;
    flood.abort();
    let _ = stop_tx.send(());
    let mut inbox = drain.await.expect("drain task");

    assert_serving(addr, &certs, &mut inbox).await;
    shutdown(inbox, server_task).await;
}

/// Exactly the permitted number of messages in a second is not a flood.
#[tokio::test]
async fn fifty_messages_in_a_burst_are_all_delivered_and_the_link_stays_open() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let link = connect_client(addr, certs.fingerprint())
        .await
        .expect("connect");
    let tx = link.0.clone();
    tokio::spawn(async move {
        for n in 0..50 {
            if tx
                .send(SignalingMessage::Ping { timestamp_ms: n })
                .await
                .is_err()
            {
                break;
            }
        }
    });
    for n in 0..50 {
        let got = recv_at_receiver(&mut inbox, "a burst message").await;
        assert!(
            matches!(got.message, SignalingMessage::Ping { timestamp_ms } if timestamp_ms == n),
            "messages arrive in order: {:?}",
            got.message
        );
    }
    assert!(!link.0.is_closed(), "50 messages must not close the link");
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn refused_connections_over_the_limit_leave_the_admitted_ones_working() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) =
        start_tuned_server(&certs, |s| s.with_limits_for_test(2, 100)).await;
    let first = connect_client(addr, certs.fingerprint()).await.unwrap();
    let second = connect_client(addr, certs.fingerprint()).await.unwrap();
    for _ in 0..5 {
        assert!(connect_client(addr, certs.fingerprint()).await.is_err());
    }
    // The admitted ones are untouched by the refusals.
    send_from_sender(
        &first.0,
        SignalingMessage::Ping { timestamp_ms: 1 },
        "a Ping on an admitted connection",
    )
    .await;
    assert!(matches!(
        recv_at_receiver(&mut inbox, "the Ping").await.message,
        SignalingMessage::Ping { timestamp_ms: 1 }
    ));
    // A freed slot is usable for a real exchange, not only a handshake.
    drop(second);
    timeout(STEP, async {
        loop {
            if connect_client(addr, certs.fingerprint()).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a slot was not given back");
    // The probe above may still hold the slot for a moment; retry until served.
    timeout(STEP, async {
        loop {
            if let Ok(link) = connect_client(addr, certs.fingerprint()).await {
                send_from_sender(
                    &link.0,
                    SignalingMessage::Ping {
                        timestamp_ms: 424_242,
                    },
                    "a Ping on the reused slot",
                )
                .await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the freed slot could not be used");
    loop {
        let got = recv_at_receiver(&mut inbox, "the Ping on the reused slot").await;
        if matches!(
            got.message,
            SignalingMessage::Ping {
                timestamp_ms: 424_242
            }
        ) {
            break;
        }
    }
    shutdown(inbox, server_task).await;
}

#[tokio::test]
async fn an_oversized_message_on_one_connection_does_not_disturb_another() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let (addr, mut inbox, server_task) = start_server(&certs).await;
    let bystander = connect_client(addr, certs.fingerprint()).await.unwrap();
    let mut abuser = connect_client(addr, certs.fingerprint()).await.unwrap();

    send_from_sender(
        &abuser.0,
        SignalingMessage::SdpOffer {
            sdp: "a".repeat(70_000),
        },
        "an oversized SdpOffer",
    )
    .await;
    assert_closed_by_server(&mut abuser, "the oversized message closes its connection").await;

    send_from_sender(
        &bystander.0,
        SignalingMessage::Ping { timestamp_ms: 7 },
        "a Ping on the bystander",
    )
    .await;
    let got = recv_at_receiver(&mut inbox, "the bystander's Ping").await;
    assert!(matches!(
        got.message,
        SignalingMessage::Ping { timestamp_ms: 7 }
    ));
    assert_serving(addr, &certs, &mut inbox).await;
    shutdown(inbox, server_task).await;
}

/// The receiver side not draining its inbox backs up one connection only. The
/// server still accepts others, and nothing is lost or reordered once drained.
#[tokio::test]
async fn a_full_inbox_stalls_only_its_own_connection() {
    let certs = CertificateManager::generate().expect("generate a certificate");
    let tls_config = certs.server_config().expect("server config");
    let server = SignalingServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), tls_config)
        .await
        .expect("bind");
    let addr = server.local_addr().expect("addr");
    let (inbox_tx, mut inbox) = mpsc::channel::<IncomingMessage>(1);
    let server_task: ServerTask = tokio::spawn(async move { server.run(inbox_tx).await });

    let stalled = connect_client(addr, certs.fingerprint()).await.unwrap();
    for n in 0..5 {
        send_from_sender(
            &stalled.0,
            SignalingMessage::Ping { timestamp_ms: n },
            "a Ping into a full inbox",
        )
        .await;
    }
    // Nobody is reading the inbox, yet a second connection is still accepted.
    let other = connect_client(addr, certs.fingerprint())
        .await
        .expect("the accept loop must not be blocked by a full inbox");
    send_from_sender(
        &other.0,
        SignalingMessage::Ping { timestamp_ms: 1000 },
        "the other connection's Ping",
    )
    .await;

    // Drain: all six arrive, each connection's messages in order.
    let mut mine = Vec::new();
    let mut theirs = Vec::new();
    for _ in 0..6 {
        let got = recv_at_receiver(&mut inbox, "a queued Ping").await;
        let SignalingMessage::Ping { timestamp_ms } = got.message else {
            panic!("unexpected {:?}", got.message);
        };
        if timestamp_ms >= 1000 {
            theirs.push(timestamp_ms);
        } else {
            mine.push(timestamp_ms);
        }
    }
    assert_eq!(mine, vec![0, 1, 2, 3, 4]);
    assert_eq!(theirs, vec![1000]);
    shutdown(inbox, server_task).await;
}

/// The reply queue is bounded: a peer that is too far behind loses messages
/// instead of growing memory. `send` says so, and works again once drained.
#[test]
fn a_full_reply_queue_drops_and_reports_it() {
    let id = ConnectionId::for_test(1);
    let (handle, mut rx) = openplay_signaling::ConnectionHandle::for_test(id, 2);
    let ping = |n| SignalingMessage::Ping { timestamp_ms: n };
    assert!(handle.send(ping(1)));
    assert!(handle.send(ping(2)));
    assert!(!handle.send(ping(3)), "over capacity: dropped, not queued");
    assert!(handle.is_connected(), "a full queue is not a disconnect");
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::Ping { timestamp_ms: 1 })
    ));
    assert!(handle.send(ping(4)), "room again after a read");
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::Ping { timestamp_ms: 2 })
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::Ping { timestamp_ms: 4 })
    ));
    drop(rx);
    assert!(!handle.send(ping(5)));
    assert!(!handle.is_connected());
}
