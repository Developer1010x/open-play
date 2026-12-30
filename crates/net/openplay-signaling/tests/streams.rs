//! `SignalingServer` and `SignalingClient` over streams they did not open
//! themselves, as with a relay. An in-memory pipe takes the place of the relay.

use openplay_crypto::{client_config_pinned, CertificateManager};
use openplay_protocol::{Capabilities, SignalingMessage};
use openplay_signaling::{IncomingMessage, SignalingClient, SignalingServer, StreamFeed};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{duplex, AsyncReadExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use url::Url;

const STEP: Duration = Duration::from_secs(5);

type Link = (
    mpsc::Sender<SignalingMessage>,
    mpsc::Receiver<SignalingMessage>,
);

struct Receiver {
    addr: SocketAddr,
    fingerprint: String,
    feed: StreamFeed,
    inbox: mpsc::Receiver<IncomingMessage>,
}

async fn start_receiver() -> Receiver {
    let dir = tempfile::tempdir().expect("create a temporary data dir");
    let certs = CertificateManager::load_or_generate(dir.path()).expect("generate a certificate");
    let tls = certs.server_config().expect("build a ServerConfig");
    let mut server = SignalingServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), tls)
        .await
        .expect("bind an ephemeral loopback port");
    let addr = server.local_addr().expect("read back the bound port");
    let feed = server.stream_feed();
    let (inbox_tx, inbox) = mpsc::channel(32);
    tokio::spawn(server.run(inbox_tx));
    Receiver {
        addr,
        fingerprint: certs.fingerprint().to_string(),
        feed,
        inbox,
    }
}

async fn connect_fed(receiver: &Receiver, pin: &str) -> anyhow::Result<Link> {
    let (ours, theirs) = duplex(16 * 1024);
    receiver.feed.offer(theirs)?;
    SignalingClient::connect_over(ours, client_config_pinned(pin)?).await
}

async fn connect_tcp(receiver: &Receiver) -> Link {
    let url = Url::parse(&format!("wss://{}", receiver.addr)).expect("build the URL");
    let tls = client_config_pinned(&receiver.fingerprint).expect("pin the certificate");
    SignalingClient::new(url, tls)
        .connect()
        .await
        .expect("connect over TCP")
}

/// Asks for a session and returns what the receiver got.
async fn ask(receiver: &mut Receiver, link: &Link, name: &str) -> IncomingMessage {
    let request = SignalingMessage::SessionRequest {
        sender_id: name.to_string(),
        display_name: name.to_string(),
        protocol_version: 3,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    link.0.send(request).await.expect("queue the request");
    timeout(STEP, receiver.inbox.recv())
        .await
        .expect("the request did not arrive")
        .expect("the receiver stopped")
}

#[tokio::test]
async fn a_session_works_over_a_given_stream() {
    let mut receiver = start_receiver().await;
    let pin = receiver.fingerprint.clone();
    let mut link = connect_fed(&receiver, &pin).await.expect("connect");

    let got = ask(&mut receiver, &link, "far").await;
    assert!(got.via_feed, "{}", got.peer);
    assert!(got.reply.send(SignalingMessage::Ping { timestamp_ms: 7 }));
    let back = timeout(STEP, link.1.recv()).await.expect("no reply");
    assert!(matches!(
        back,
        Some(SignalingMessage::Ping { timestamp_ms: 7 })
    ));

    // The receiver learns that the sender is gone, as over TCP.
    drop(link);
    timeout(STEP, async {
        while got.reply.is_connected() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the receiver still thinks the sender is connected");
}

/// The receiver keeps its cooldown and its limit per address. With one address for
/// all, a refused sender would lock out the others behind the same relay.
#[tokio::test]
async fn each_fed_connection_has_its_own_address() {
    let mut receiver = start_receiver().await;
    let pin = receiver.fingerprint.clone();
    let mut links = Vec::new();
    let mut addresses = HashSet::new();
    // More than the three which one address may have.
    for _ in 0..5 {
        let link = connect_fed(&receiver, &pin).await.expect("connect");
        let got = ask(&mut receiver, &link, "far").await;
        assert!(got.via_feed);
        addresses.insert(got.peer.ip());
        links.push(link);
    }
    assert_eq!(addresses.len(), 5);

    let near = connect_tcp(&receiver).await;
    let got = ask(&mut receiver, &near, "near").await;
    assert!(!got.via_feed, "{}", got.peer);
}

#[tokio::test]
async fn fed_connections_cannot_take_all_the_slots() {
    let mut receiver = start_receiver().await;
    let mut silent: Vec<DuplexStream> = Vec::new();
    for _ in 0..8 {
        let (ours, theirs) = duplex(1024);
        receiver.feed.offer(theirs).expect("the server is running");
        silent.push(ours);
        // Let the server take it, the feed itself holds only a few.
        tokio::task::yield_now().await;
    }

    let (mut ours, theirs) = duplex(1024);
    timeout(STEP, async {
        let mut theirs = Some(theirs);
        while let Some(stream) = theirs.take() {
            if receiver.feed.offer(stream).is_err() {
                // The feed was still full, and dropped it. Try with a new one.
                let (a, b) = duplex(1024);
                (ours, theirs) = (a, Some(b));
                tokio::task::yield_now().await;
            }
        }
    })
    .await
    .expect("the server does not take streams");
    let end = timeout(STEP, ours.read(&mut [0; 1])).await;
    assert!(
        matches!(end, Ok(Ok(0))),
        "the ninth was not closed: {end:?}"
    );

    let near = connect_tcp(&receiver).await;
    ask(&mut receiver, &near, "near").await;
}

#[tokio::test]
async fn a_wrong_certificate_is_refused_over_a_given_stream_too() {
    let receiver = start_receiver().await;
    let other = "00".repeat(32);
    assert!(connect_fed(&receiver, &other).await.is_err());
}

#[tokio::test]
async fn dropping_the_feed_leaves_tcp_working() {
    let mut receiver = start_receiver().await;
    // A feed of another server takes its place, so the first one is dropped.
    receiver.feed = start_receiver().await.feed;
    let near = connect_tcp(&receiver).await;
    ask(&mut receiver, &near, "near").await;
}

#[tokio::test]
async fn a_stopped_server_takes_no_stream() {
    let receiver = start_receiver().await;
    let feed = receiver.feed.clone();
    drop(receiver);
    timeout(STEP, async {
        loop {
            let (_ours, theirs) = duplex(1024);
            if feed.offer(theirs).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the feed of a stopped server still takes streams");
}

/// Once the receiver has closed a connection, nothing more from it may reach the
/// receiver, even while our last messages are still stuck on the way out.
#[tokio::test]
async fn nothing_is_passed_on_after_close_was_requested() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let mut receiver = start_receiver().await;
    let (ours, theirs) = duplex(16 * 1024);
    receiver.feed.offer(theirs).expect("the server is running");
    let tls = tokio_rustls::TlsConnector::from(
        client_config_pinned(&receiver.fingerprint).expect("pin the certificate"),
    );
    let name = rustls::pki_types::ServerName::try_from("receiver.invalid").unwrap();
    let tls = tls.connect(name, ours).await.expect("TLS");
    let (ws, _) = tokio_tungstenite::client_async("wss://receiver.invalid/", tls)
        .await
        .expect("WebSocket");
    // This sender never reads, so what the receiver sends gets stuck.
    let (mut to_receiver, _never_read) = ws.split();
    let text = |message: &SignalingMessage| Message::Text(serde_json::to_string(message).unwrap());

    let request = SignalingMessage::SessionRequest {
        sender_id: "s".into(),
        display_name: "Stuck".into(),
        protocol_version: 3,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    to_receiver.send(text(&request)).await.unwrap();
    let got = timeout(STEP, receiver.inbox.recv())
        .await
        .expect("no request")
        .expect("server gone");
    for _ in 0..32 {
        let sdp = "a".repeat(15_000);
        got.reply.send(SignalingMessage::SdpOffer { sdp });
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    got.reply.close();

    let ping = SignalingMessage::Ping { timestamp_ms: 1 };
    to_receiver.send(text(&ping)).await.unwrap();
    let after = timeout(Duration::from_millis(500), receiver.inbox.recv()).await;
    assert!(after.is_err(), "passed on after close: {after:?}");
}
