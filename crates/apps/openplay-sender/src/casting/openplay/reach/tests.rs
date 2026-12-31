//! The sender's own connect and handshake, through the real relay to a real signaling
//! server, in one process on 127.0.0.1. Only the person at the receiver, and what the
//! receiver answers, is written by hand here. This says nothing about two networks.

use super::super::handshake::{wait_for_session_accept, Admission, Handshake};
use super::*;
use openplay_crypto::CertificateManager;
use openplay_relay::{RelayConfig, RelayServer};
use openplay_signaling::{IncomingMessage, SignalingServer};
use std::time::Duration;

const STEP: Duration = Duration::from_secs(10);
const CODE: &str = "123456";

struct Receiver {
    fingerprint: String,
    inbox: mpsc::Receiver<IncomingMessage>,
    target: ReachTarget,
}

async fn start_relay() -> SocketAddr {
    let config = RelayConfig {
        refusal_delay: Duration::from_millis(10),
        ..RelayConfig::default()
    };
    let server = RelayServer::bind("127.0.0.1:0".parse().unwrap(), None, config)
        .await
        .unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.run(std::future::pending()));
    addr
}

/// A parked receiver, and what its user would tell us to type.
async fn start_receiver() -> Receiver {
    let relay = format!("ws://{}", start_relay().await);
    let dir = tempfile::tempdir().unwrap();
    let certs = CertificateManager::load_or_generate(dir.path()).unwrap();
    let tls = certs.server_config().unwrap();
    let mut server = SignalingServer::bind("127.0.0.1:0".parse().unwrap(), tls)
        .await
        .unwrap();
    let feed = server.stream_feed();
    let (inbox_tx, inbox) = mpsc::channel(8);
    tokio::spawn(server.run(inbox_tx));

    let client = ReachClient::new(relay.parse().unwrap()).unwrap();
    let parked = client.park().await.unwrap();
    let id = parked.id().to_text().to_lowercase();
    tokio::spawn(async move { feed.offer(parked.paired().await.unwrap()).unwrap() });
    Receiver {
        fingerprint: certs.fingerprint().to_string(),
        inbox,
        target: ReachTarget::typed(&relay, &id, "").unwrap(),
    }
}

/// Connects, asks for a session and runs the handshake. `typed` is what the user types
/// when asked for the code.
async fn cast(target: &ReachTarget, typed: &str) -> anyhow::Result<Admission> {
    let mut connection = target.connect().await?;
    let request = SignalingMessage::SessionRequest {
        sender_id: "far".into(),
        display_name: "Far away".into(),
        protocol_version: openplay_common::PROTOCOL_VERSION,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    connection.outgoing.send(request).await.unwrap();
    let control = CastControl::new(None);
    let (status, _status_rx) = mpsc::unbounded_channel();
    let typist = control.clone();
    let typed = typed.to_string();
    tokio::spawn(async move {
        while !typist.wants_code() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        typist.submit_code(typed);
    });
    let handshake = Handshake {
        fingerprint: &connection.fingerprint,
        secret: None,
        store: None,
        control: &control,
        status: &status,
        files_only: false,
    };
    let answer = wait_for_session_accept(&connection.outgoing, &mut connection.incoming, handshake);
    tokio::time::timeout(STEP, answer).await.expect("stuck")
}

impl Receiver {
    async fn next(&mut self) -> IncomingMessage {
        let next = tokio::time::timeout(STEP, self.inbox.recv());
        next.await.expect("no message").expect("closed")
    }

    /// Someone presses Allow, and the receiver checks the code as the real one does.
    async fn allow(&mut self) {
        let request = self.next().await;
        assert!(request.via_feed);
        let (exchange, message) = CodeExchange::start(Side::Receiver, CODE, &self.fingerprint);
        request.reply.send(SignalingMessage::PairingChallenge {
            receiver_pub_ecdh: message,
        });
        let SignalingMessage::PairingResponse {
            sender_pub_ecdh,
            pin_proof,
        } = self.next().await.message
        else {
            panic!("expected the code");
        };
        let key = exchange.finish(&sender_pub_ecdh).unwrap();
        if !key.verify(Side::Sender, &pin_proof) {
            request.reply.send(SignalingMessage::SessionReject {
                reason: RejectReason::WrongCode,
                wait_secs: None,
            });
            return;
        }
        request.reply.send(SignalingMessage::PairingConfirm {
            confirm: key.proof(Side::Receiver),
            receiver_cert_fingerprint: self.fingerprint.clone(),
        });
        request.reply.send(SignalingMessage::SessionAccept {
            receiver_id: "Board".into(),
            negotiated: openplay_protocol::NegotiatedParams {
                video_codec: "h264".into(),
                audio_codec: None,
                max_bitrate_kbps: 1000,
                framerate: 30,
                screen: None,
            },
            data_channels: false,
        });
    }
}

#[tokio::test]
async fn allow_and_the_right_code_let_us_in_through_the_relay() {
    let mut receiver = start_receiver().await;
    let target = receiver.target.clone();
    let (admission, ()) = tokio::join!(cast(&target, CODE), receiver.allow());
    assert!(matches!(admission, Ok(Admission::Accepted { .. })));

    // The ID is used up.
    let again = target.connect().await.err().expect("connected again");
    assert!(again.to_string().contains("no such ID"), "{again}");
}

#[tokio::test]
async fn a_wrong_code_is_final() {
    let mut receiver = start_receiver().await;
    let target = receiver.target.clone();
    let (admission, ()) = tokio::join!(cast(&target, "654321"), receiver.allow());
    let error = admission.expect_err("let in with a wrong code").to_string();
    assert!(error.contains("Wrong code"), "{error}");
}

#[tokio::test]
async fn deny_is_final() {
    let mut receiver = start_receiver().await;
    let target = receiver.target.clone();
    let deny = async {
        let request = receiver.next().await;
        request.reply.send(SignalingMessage::SessionReject {
            reason: RejectReason::Denied,
            wait_secs: None,
        });
    };
    let (admission, ()) = tokio::join!(cast(&target, CODE), deny);
    let error = admission.expect_err("let in after Deny").to_string();
    assert!(error.contains("declined"), "{error}");
}

fn reach(stun: &str) -> CastRoute {
    ReachTarget::typed("relay.example.org", "0000-0000-000", stun)
        .unwrap()
        .into()
}

fn direct(fingerprint: Option<&str>) -> CastRoute {
    OpenPlayTarget {
        addrs: vec!["192.168.1.5:7290".parse().unwrap()],
        fingerprint: fingerprint.map(str::to_string),
    }
    .into()
}

/// A retry with a used ID can only be refused. And it must say what to do.
#[test]
fn a_reach_cast_never_reconnects_and_a_direct_one_still_does() {
    let ends = || {
        [
            Ok(SessionOutcome::Lost("The link is gone".into())),
            Ok(SessionOutcome::LostEarly("No sound".into())),
            Ok(SessionOutcome::NotStarted("Busy".into())),
            Err(anyhow::anyhow!(NO_DIRECT)),
        ]
    };
    for end in ends() {
        let error = reach("").last_word(end).expect_err("it would go on");
        assert!(error.to_string().contains(ID_IS_USED), "{error}");
    }
    for end in ends().into_iter().take(3) {
        assert!(direct(None).last_word(end).is_ok());
    }

    // Nothing was used up here, so nothing is said about it.
    let not_reached = reach("").last_word(Ok(SessionOutcome::NotReached("Relay down".into())));
    assert!(matches!(not_reached, Ok(SessionOutcome::NotReached(r)) if r == "Relay down"));
    let ended = reach("").last_word(Ok(SessionOutcome::Ended));
    assert!(matches!(ended, Ok(SessionOutcome::Ended)));
    let stopped = reach("").last_word(Err(anyhow::anyhow!("Casting stopped by user")));
    let stopped = stopped.expect_err("Stop is an end").to_string();
    assert_eq!(stopped, "Casting stopped by user");
}

#[test]
fn only_reach_has_a_stun_server_and_only_the_one_typed() {
    assert_eq!(reach("").stun(), None);
    assert_eq!(
        reach("stun.example.org").stun(),
        Some("stun://stun.example.org:3478")
    );
    for fingerprint in [None, Some("aabb")] {
        assert_eq!(direct(fingerprint).stun(), None);
        assert!(!direct(fingerprint).is_reach());
    }
}

#[test]
fn what_is_typed_is_checked_before_anything_is_sent() {
    let typed = |relay, id, stun| ReachTarget::typed(relay, id, stun);
    assert!(typed("relay.example.org", " 0000 0000 oo0 ", "").is_ok());
    for (relay, id, stun) in [
        ("", "0000-0000-000", ""),
        ("ws://relay.example.org", "0000-0000-000", ""),
        ("relay.example.org", "", ""),
        ("relay.example.org", "0000-0000-001", ""),
        ("relay.example.org", "0000-0000-000", "turn://x"),
    ] {
        assert!(typed(relay, id, stun).is_err(), "{relay} {id} {stun}");
    }
}

#[test]
fn the_id_is_not_in_debug_output() {
    let route = ReachTarget::typed("relay.example.org", "0123-4567-89", "");
    assert!(route.is_err(), "too short, so the next line must be right");
    let id = ReachId::random();
    let target = ReachTarget::typed("relay.example.org", &id.to_text(), "").unwrap();
    let receiver = crate::receiver_list::DiscoveredReceiver::reach(target);
    assert!(!format!("{receiver:?}").contains(&id.to_text()[..4]));
    assert!(receiver.key().starts_with("reach-"));
    assert!(!receiver.is_manual() && receiver.addrs().is_empty());
}
