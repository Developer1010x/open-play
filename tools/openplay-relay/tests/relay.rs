//! The relay's own behaviour on real sockets: IDs, limits, closing, TLS, proxies.

mod common;

use clap::Parser;
use common::{loopback, TestRelay, STEP};
use futures_util::{SinkExt, StreamExt};
use openplay_reach::{ReachClient, ReachError, ReachId, RelayStream};
use openplay_relay::{cli::Args, RelayConfig, RelayServer};
use rustls::RootCertStore;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type RawSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A WebSocket without our client on it, to send what the client never would.
async fn raw(relay: &TestRelay, path: &str, forwarded: Option<&str>) -> Result<RawSocket, WsError> {
    let mut request = format!("ws://{}{path}", relay.addr).into_client_request()?;
    if let Some(client) = forwarded {
        let value = client.parse().expect("a header value");
        request.headers_mut().insert("x-forwarded-for", value);
    }
    let (socket, _) = timeout(STEP, connect_async(request))
        .await
        .expect("the relay did not answer")?;
    Ok(socket)
}

/// The next text or binary frame, or `None` if the relay closed.
async fn next_frame(socket: &mut RawSocket) -> Option<Message> {
    loop {
        match timeout(STEP, socket.next()).await.expect("no frame") {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(frame @ (Message::Text(_) | Message::Binary(_)))) => return Some(frame),
            _ => return None,
        }
    }
}

/// Two raw sockets, joined by the relay.
async fn raw_pipe(relay: &TestRelay) -> (RawSocket, RawSocket) {
    let mut receiver = raw(relay, "/park", None).await.expect("park");
    let Some(Message::Text(parked)) = next_frame(&mut receiver).await else {
        panic!("no ID");
    };
    let id = parked.split('"').nth(5).expect("the ID in the JSON");
    let mut sender = raw(relay, "/connect", None).await.expect("connect");
    let request = format!(r#"{{"id":"{id}"}}"#);
    sender.send(Message::Text(request)).await.expect("send");
    for socket in [&mut receiver, &mut sender] {
        let paired = Message::Text(r#"{"paired":true}"#.into());
        assert_eq!(next_frame(socket).await, Some(paired));
    }
    (receiver, sender)
}

async fn pipe(relay: &TestRelay) -> (RelayStream, RelayStream) {
    let parked = relay.client().park().await.expect("park");
    let id = parked.id().clone();
    let client = relay.client();
    let (receiver, sender) = tokio::join!(parked.paired(), client.connect(&id));
    (receiver.expect("paired"), sender.expect("connected"))
}

/// Reads to the end. A reset counts as an end too.
async fn read_to_end(stream: &mut RelayStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = timeout(STEP, stream.read_to_end(&mut bytes))
        .await
        .expect("the pipe was not closed");
    bytes
}

#[tokio::test]
async fn bytes_cross_unchanged_in_both_directions() {
    let relay = TestRelay::start(|_| {}).await;
    let (receiver, sender) = pipe(&relay).await;
    let there: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let back: Vec<u8> = there.iter().rev().copied().collect();

    let one_end = |stream: RelayStream, send: Vec<u8>, expect: Vec<u8>| async move {
        let (mut from, mut to) = tokio::io::split(stream);
        let sending = async {
            to.write_all(&send).await.unwrap();
            to.flush().await.unwrap();
        };
        let mut got = vec![0; expect.len()];
        let (_, read) = tokio::join!(sending, from.read_exact(&mut got));
        read.unwrap();
        assert!(got == expect, "the bytes changed on the way");
        (from, to)
    };
    let both = async {
        tokio::join!(
            one_end(sender, there.clone(), back.clone()),
            one_end(receiver, back, there),
        )
    };
    let _ends = timeout(STEP, both).await.expect("the pipe is stuck");
    assert_eq!(relay.handle.stats().bytes, 400_000);
}

#[tokio::test]
async fn either_side_closing_closes_the_other_and_frees_everything() {
    let relay = TestRelay::start(|_| {}).await;
    for sender_leaves in [true, false] {
        for politely in [true, false] {
            let (receiver, sender) = pipe(&relay).await;
            let (mut leaves, mut stays) = if sender_leaves {
                (sender, receiver)
            } else {
                (receiver, sender)
            };
            leaves.write_all(b"last words").await.unwrap();
            leaves.flush().await.unwrap();
            if politely {
                leaves.shutdown().await.unwrap();
            }
            drop(leaves);
            assert_eq!(read_to_end(&mut stays).await, b"last words");
            drop(stays);
            relay
                .wait_for("something is still counted", |s| {
                    s.connections + s.parked + s.pipes == 0
                })
                .await;
        }
    }
}

#[tokio::test]
async fn every_kind_of_wrong_id_gets_the_same_late_answer() {
    const DELAY: Duration = Duration::from_millis(100);
    let relay = TestRelay::start(|c| {
        c.refusal_delay = DELAY;
        c.id_ttl = Duration::from_secs(1);
    })
    .await;

    // Used once, and its pipe still open.
    let parked = relay.client().park().await.expect("park");
    let consumed = parked.id().to_text();
    let _receiver = tokio::spawn(parked.paired());
    let _pipe = relay
        .client()
        .connect(&consumed.parse().unwrap())
        .await
        .expect("first use");
    // Given up by its receiver.
    let left = relay.client().park().await.expect("park");
    let gone = left.id().to_text();
    drop(left);
    // Its time is over, though nobody left.
    let forgotten = relay.client().park().await.expect("park");
    let expired = forgotten.id().to_text();
    let end = timeout(STEP, forgotten.paired())
        .await
        .expect("still valid");
    assert!(matches!(end, Err(ReachError::Expired)), "{end:?}");
    relay.wait_for("still parked", |s| s.parked == 0).await;

    let unknown = ReachId::random().to_text();
    let id = |id: &str| Message::Text(format!(r#"{{"id":"{id}"}}"#));
    for (what, request) in [
        ("unknown", id(&unknown)),
        ("consumed", id(&consumed)),
        ("gone", id(&gone)),
        ("expired", id(&expired)),
        ("wrong check character", id("0000-0000-001")),
        ("not an ID", id("hello")),
        ("not JSON", Message::Text("hello".into())),
        ("binary", Message::Binary(vec![1, 2, 3])),
    ] {
        let mut socket = raw(&relay, "/connect", None).await.expect("connect");
        let asked = Instant::now();
        socket.send(request).await.expect("send");
        let answer = next_frame(&mut socket).await;
        assert_eq!(
            answer,
            Some(Message::Text(r#"{"error":"no"}"#.into())),
            "{what}"
        );
        assert!(asked.elapsed() >= DELAY, "{what} was answered early");
        assert_eq!(next_frame(&mut socket).await, None, "{what}");
    }
    assert_eq!(relay.handle.stats().wrong_ids, 8);
}

#[tokio::test]
async fn an_expired_id_is_told_to_the_receiver_and_unknown_to_a_sender() {
    let relay = TestRelay::start(|c| c.id_ttl = Duration::from_millis(50)).await;
    let parked = relay.client().park().await.expect("park");
    let id = parked.id().clone();
    let end = timeout(STEP, parked.paired()).await.expect("never expired");
    assert!(matches!(end, Err(ReachError::Expired)), "{end:?}");
    let answer = relay.client().connect(&id).await;
    assert!(matches!(answer, Err(ReachError::UnknownId)), "{answer:?}");
}

#[tokio::test]
async fn too_many_wrong_ids_make_the_address_wait_and_keep_good_ids_whole() {
    let relay = TestRelay::start(|c| c.failures_per_ip = 1).await;
    let parked = relay.client().park().await.expect("park");
    let wrong = relay.client().connect(&ReachId::random()).await;
    assert!(matches!(wrong, Err(ReachError::UnknownId)), "{wrong:?}");
    let right = relay.client().connect(parked.id()).await;
    assert!(matches!(right, Err(ReachError::Busy)), "{right:?}");
    assert_eq!(relay.handle.stats().parked, 1, "the ID was used up");
}

#[tokio::test]
async fn a_full_relay_refuses_and_takes_again_when_there_is_room() {
    let relay = TestRelay::start(|c| {
        c.max_parked_per_ip = 1;
        c.max_pipes = 1;
    })
    .await;
    let first = relay.client().park().await.expect("park");
    let second = relay.client().park().await;
    assert!(matches!(second, Err(ReachError::Busy)));
    drop(first);
    relay.wait_for("still parked", |s| s.parked == 0).await;

    let open = pipe(&relay).await;
    let parked = relay.client().park().await.expect("park");
    let refused = relay.client().connect(parked.id()).await;
    assert!(matches!(refused, Err(ReachError::Busy)), "{refused:?}");
    drop(open);
    relay
        .wait_for("the pipe is still open", |s| s.pipes == 0)
        .await;
    let client = relay.client();
    let id = parked.id().clone();
    let (receiver, sender) = tokio::join!(parked.paired(), client.connect(&id));
    assert!(receiver.is_ok() && sender.is_ok());
}

#[tokio::test]
async fn connections_over_the_cap_and_the_rate_are_dropped() {
    for limit_the_rate in [false, true] {
        let relay = TestRelay::start(|c| {
            if limit_the_rate {
                c.connections_per_minute_per_ip = 2;
            } else {
                c.max_connections_per_ip = 2;
            }
        })
        .await;
        let first = relay.client().park().await.expect("park");
        let _second = relay.client().park().await.expect("park");
        let third = relay.client().park().await;
        assert!(matches!(third, Err(ReachError::Unreachable(_))));

        drop(first);
        relay
            .wait_for("still connected", |s| s.connections == 1)
            .await;
        // Room again under the cap, but not under the rate.
        assert_eq!(relay.client().park().await.is_err(), limit_the_rate);
    }
}

#[tokio::test]
async fn a_frame_of_64_kib_passes_and_a_bigger_one_closes_the_pipe() {
    let relay = TestRelay::start(|_| {}).await;
    let (mut receiver, mut sender) = raw_pipe(&relay).await;
    let biggest = Message::Binary(vec![7; 64 * 1024]);
    sender.send(biggest.clone()).await.expect("send");
    assert_eq!(next_frame(&mut receiver).await, Some(biggest));

    // The relay may close before all of it is sent.
    let _ = sender.send(Message::Binary(vec![7; 64 * 1024 + 1])).await;
    assert_eq!(next_frame(&mut receiver).await, None);
    assert_eq!(next_frame(&mut sender).await, None);
}

#[tokio::test]
async fn text_inside_a_pipe_closes_it() {
    let relay = TestRelay::start(|_| {}).await;
    let (mut receiver, mut sender) = raw_pipe(&relay).await;
    let _ = sender.send(Message::Text("hello".into())).await;
    assert_eq!(next_frame(&mut receiver).await, None);
}

#[tokio::test]
async fn a_pipe_is_closed_at_its_byte_cap() {
    let relay = TestRelay::start(|c| c.max_pipe_bytes = 100_000).await;
    let (mut receiver, mut sender) = pipe(&relay).await;
    // Both directions count: 40 000 + 40 000 fit, another 40 000 do not.
    receiver.write_all(&[1; 40_000]).await.unwrap();
    receiver.flush().await.unwrap();
    sender.read_exact(&mut vec![0; 40_000]).await.unwrap();
    let _ = sender.write_all(&[2; 40_000]).await;
    let _ = sender.write_all(&[3; 40_000]).await;
    let _ = sender.flush().await;
    let got = read_to_end(&mut receiver).await;
    assert!(got.starts_with(&[2; 40_000]) && got.len() < 60_000);
    relay.wait_for("still open", |s| s.pipes == 0).await;
}

#[tokio::test]
async fn a_silent_pipe_is_closed() {
    let relay = TestRelay::start(|c| c.idle_timeout = Duration::from_millis(100)).await;
    let (mut receiver, mut sender) = pipe(&relay).await;
    assert!(read_to_end(&mut receiver).await.is_empty());
    assert!(read_to_end(&mut sender).await.is_empty());
}

#[tokio::test]
async fn a_parked_receiver_stays_as_long_as_it_answers_pings() {
    const IDLE: Duration = Duration::from_millis(500);
    let relay = TestRelay::start(|c| {
        c.idle_timeout = IDLE;
        c.ping_interval = Duration::from_millis(50);
    })
    .await;
    // Pongs are sent while the connection is being read, so this one sends none.
    let _vanished = relay.client().park().await.expect("park");
    let alive = relay.client().park().await.expect("park");
    let id = alive.id().clone();
    let waiting = tokio::spawn(alive.paired());

    tokio::time::sleep(IDLE * 2).await;
    relay
        .wait_for("not just one parked", |s| s.parked == 1)
        .await;
    relay.client().connect(&id).await.expect("the ID works");
    let receiver = waiting.await.expect("no panic");
    assert!(receiver.is_ok(), "{receiver:?}");
}

#[tokio::test]
async fn a_side_which_does_not_read_stalls_its_pipe_and_is_closed() {
    let relay = TestRelay::start(|c| {
        c.stall_timeout = Duration::from_millis(200);
        c.max_pipe_bytes = u64::MAX;
        c.bytes_per_second = u64::MAX;
    })
    .await;
    let (_does_not_read, mut sender) = pipe(&relay).await;
    let mut sent = 0u64;
    let ended = timeout(STEP, async {
        while sender.write_all(&[0; 32 * 1024]).await.is_ok() {
            sent += 32 * 1024;
        }
    })
    .await;
    assert!(ended.is_ok(), "still open after {sent} bytes");
    // What the relay took on is no more than what the sockets hold.
    let taken = relay.handle.stats().bytes;
    assert!(taken < 64 * 1024 * 1024, "the relay took {taken} bytes");
    relay.wait_for("still open", |s| s.pipes == 0).await;
}

#[tokio::test]
async fn who_says_nothing_is_dropped_at_the_deadline() {
    let relay = TestRelay::start(|c| c.handshake_timeout = Duration::from_millis(100)).await;
    let mut silent = TcpStream::connect(relay.addr).await.expect("connect");
    let end = timeout(STEP, silent.read(&mut [0; 1])).await;
    assert!(matches!(end, Ok(Ok(0) | Err(_))), "{end:?}");

    // Upgraded, but no ID follows.
    let mut no_id = raw(&relay, "/connect", None).await.expect("connect");
    assert_eq!(next_frame(&mut no_id).await, None);
}

/// A web page must not be able to use its visitors' browsers.
#[tokio::test]
async fn a_browser_is_refused_and_our_own_client_is_not() {
    let relay = TestRelay::start(|_| {}).await;
    for path in ["/park", "/connect"] {
        let url = format!("ws://{}{path}", relay.addr);
        let mut request = url.into_client_request().unwrap();
        let origin = "https://example.org".parse().unwrap();
        request.headers_mut().insert("origin", origin);
        let answer = connect_async(request).await.map(|(socket, _)| socket);
        assert_eq!(status(answer), 403, "{path}");
    }
    assert_eq!(relay.handle.stats().refused, 2);
    pipe(&relay).await;
}

/// The number comes from the relay, which is not trusted.
#[tokio::test]
async fn an_id_which_is_valid_for_too_long_is_not_believed() {
    let day = Duration::from_secs(24 * 60 * 60);
    let relay = TestRelay::start(|c| c.id_ttl = day).await;
    assert!(relay.client().park().await.is_ok());
    let relay = TestRelay::start(|c| c.id_ttl = day + Duration::from_secs(1)).await;
    let answer = relay.client().park().await;
    assert!(matches!(answer, Err(ReachError::Protocol)));
}

#[tokio::test]
async fn an_unknown_path_is_not_found() {
    let relay = TestRelay::start(|_| {}).await;
    assert_eq!(status(raw(&relay, "/", None).await), 404);
}

/// The HTTP status of a refused upgrade.
fn status(answer: Result<RawSocket, WsError>) -> u16 {
    match answer {
        Err(WsError::Http(response)) => response.status().as_u16(),
        other => panic!("expected an HTTP error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_forwarded_address_counts_only_from_a_trusted_proxy() {
    // Without a trusted proxy the header is ignored: both count for 127.0.0.1.
    let relay = TestRelay::start(|c| c.max_parked_per_ip = 1).await;
    let mut first = raw(&relay, "/park", Some("192.0.2.1")).await.unwrap();
    assert!(is_parked(&mut first).await);
    let mut second = raw(&relay, "/park", Some("192.0.2.2")).await.unwrap();
    assert!(!is_parked(&mut second).await);

    // With one, each client counts for itself, by the address the proxy added.
    let relay = TestRelay::start(|c| {
        c.max_parked_per_ip = 1;
        c.connections_per_minute_per_ip = 2;
        c.trusted_proxies = vec![IpAddr::from([127, 0, 0, 1])];
    })
    .await;
    let mut first = raw(&relay, "/park", Some("192.0.2.1")).await.unwrap();
    assert!(is_parked(&mut first).await);
    let mut second = raw(&relay, "/park", Some("192.0.2.2")).await.unwrap();
    assert!(is_parked(&mut second).await);
    let mut again = raw(&relay, "/park", Some("9.9.9.9, 192.0.2.1"))
        .await
        .unwrap();
    assert!(!is_parked(&mut again).await);
    assert_eq!(status(raw(&relay, "/park", Some("192.0.2.1")).await), 429);
    assert_eq!(status(raw(&relay, "/park", None).await), 400);

    // And nobody gets around the proxy.
    let relay = TestRelay::start(|c| c.trusted_proxies = vec![IpAddr::from([10, 0, 0, 1])]).await;
    assert!(raw(&relay, "/park", Some("192.0.2.1")).await.is_err());
    assert_eq!(relay.handle.stats().refused, 1);
}

async fn is_parked(socket: &mut RawSocket) -> bool {
    match next_frame(socket).await {
        Some(Message::Text(json)) if json.starts_with(r#"{"parked""#) => true,
        Some(Message::Text(json)) if json == r#"{"error":"busy"}"# => false,
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn stopping_closes_everyone() {
    let relay = TestRelay::start(|_| {}).await;
    let parked = relay.client().park().await.expect("park");
    let (mut receiver, mut sender) = pipe(&relay).await;
    let addr = relay.addr;
    // Together, because the relay waits a moment for the others to close.
    let (_, waited, _, _) = tokio::join!(
        relay.stop(),
        parked.paired(),
        read_to_end(&mut receiver),
        read_to_end(&mut sender),
    );
    assert!(matches!(waited, Err(ReachError::Closed)), "{waited:?}");
    assert!(TcpStream::connect(addr).await.is_err(), "still listening");
}

/// The outer TLS, with the certificate read from files as the binary does.
#[tokio::test]
async fn the_relays_certificate_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let relay_for = |name: &str| {
        let made = rcgen::generate_simple_self_signed([name.to_string()]).unwrap();
        let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
        std::fs::write(&cert, made.cert.pem()).unwrap();
        std::fs::write(&key, made.key_pair.serialize_pem()).unwrap();
        let args = Args::try_parse_from([
            "openplay-relay",
            "--tls-cert",
            cert.to_str().unwrap(),
            "--tls-key",
            key.to_str().unwrap(),
        ])
        .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(made.cert.der().clone()).unwrap();
        (args.tls_config().unwrap(), roots)
    };
    let (tls, good_roots) = relay_for("127.0.0.1");
    let (_, other_roots) = relay_for("127.0.0.1");
    let (wrong_name_tls, wrong_name_roots) = relay_for("relay.example.org");

    for (tls, roots, trusted) in [
        (tls.clone(), good_roots, true),
        (tls, other_roots, false),
        (wrong_name_tls, wrong_name_roots, false),
    ] {
        let server = RelayServer::bind(loopback(), tls, RelayConfig::default())
            .await
            .unwrap();
        let address = format!("wss://{}", server.local_addr().unwrap());
        let task = tokio::spawn(server.run(std::future::pending()));
        let client = ReachClient::with_roots(address.parse().unwrap(), roots).unwrap();
        match client.park().await {
            Ok(_) => assert!(trusted, "an untrusted certificate was accepted"),
            Err(e) => assert!(!trusted && matches!(e, ReachError::Unreachable(_)), "{e}"),
        }
        task.abort();
    }
}
