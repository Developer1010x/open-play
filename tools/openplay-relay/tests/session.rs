//! A real `SignalingServer` and a real `SignalingClient` which meet at a relay.
//! All in one process: this says nothing about two networks.

mod common;

use common::{Receiver, TestRelay, STEP};
use openplay_crypto::client_config_unpinned;
use openplay_crypto::pairing::{CodeExchange, Side};
use openplay_protocol::{Capabilities, SignalingMessage};
use openplay_reach::ReachId;
use openplay_signaling::{IncomingMessage, SignalingClient};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// A sender which reached somebody through the relay.
struct Sender {
    to: mpsc::Sender<SignalingMessage>,
    from: mpsc::Receiver<SignalingMessage>,
    /// The certificate it was shown.
    fingerprint: String,
}

impl Sender {
    async fn connect(relay: &TestRelay, id: &ReachId) -> Self {
        let pipe = relay.client().connect(id).await.expect("use the ID");
        let (tls, seen) = client_config_unpinned().expect("a ClientConfig");
        let (to, from) = SignalingClient::connect_over(pipe, tls)
            .await
            .expect("TLS and WebSocket inside the pipe");
        let fingerprint = seen.lock().unwrap().clone().expect("a certificate");
        Self {
            to,
            from,
            fingerprint,
        }
    }

    async fn send(&self, message: SignalingMessage) {
        self.to.send(message).await.expect("queue a message");
    }

    async fn next(&mut self, what: &str) -> SignalingMessage {
        timeout(STEP, self.from.recv())
            .await
            .unwrap_or_else(|_| panic!("{what} did not arrive"))
            .unwrap_or_else(|| panic!("closed before {what}"))
    }

    async fn ask(&self) {
        self.send(SignalingMessage::SessionRequest {
            sender_id: "far".to_string(),
            display_name: "Far away".to_string(),
            protocol_version: 3,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        })
        .await;
    }

    /// Answers the receiver's challenge with `code`. Gives back whether the
    /// receiver then proved that it knows the code too.
    async fn answer(&mut self, code: &str) -> bool {
        let SignalingMessage::PairingChallenge { receiver_pub_ecdh } =
            self.next("the challenge").await
        else {
            panic!("expected a challenge");
        };
        let (exchange, message) = CodeExchange::start(Side::Sender, code, &self.fingerprint);
        let key = exchange
            .finish(&receiver_pub_ecdh)
            .expect("a valid message");
        self.send(SignalingMessage::PairingResponse {
            sender_pub_ecdh: message,
            pin_proof: key.proof(Side::Sender),
        })
        .await;
        match self.next("the receiver's proof").await {
            SignalingMessage::PairingConfirm { confirm, .. } => {
                key.verify(Side::Receiver, &confirm)
            }
            other => panic!("expected a proof, got {other:?}"),
        }
    }
}

/// The receiver's side of the code. Returns whether the sender's proof was good, and
/// the request. It always sends its own proof, so that the sender's check is tested
/// too (a real receiver stops at a bad proof).
async fn challenge(receiver: &mut Receiver, code: &str) -> (bool, IncomingMessage) {
    let request = receiver.next("the request").await;
    assert!(matches!(
        request.message,
        SignalingMessage::SessionRequest { .. }
    ));
    let (exchange, message) =
        CodeExchange::start(Side::Receiver, code, receiver.certs.fingerprint());
    request.reply.send(SignalingMessage::PairingChallenge {
        receiver_pub_ecdh: message,
    });
    let answer = receiver.next("the code answer").await;
    let SignalingMessage::PairingResponse {
        sender_pub_ecdh,
        pin_proof,
    } = answer.message
    else {
        panic!("expected a code answer");
    };
    let key = exchange.finish(&sender_pub_ecdh).expect("a valid message");
    request.reply.send(SignalingMessage::PairingConfirm {
        confirm: key.proof(Side::Receiver),
        receiver_cert_fingerprint: receiver.certs.fingerprint().to_string(),
    });
    (key.verify(Side::Sender, &pin_proof), request)
}

#[tokio::test]
async fn the_code_exchange_and_signaling_work_through_the_relay() {
    let relay = TestRelay::start(|_| {}).await;
    let mut receiver = Receiver::start(|server| server).await;
    let id = receiver.park(&relay).await;
    let mut sender = Sender::connect(&relay, &id).await;
    assert_eq!(sender.fingerprint, receiver.certs.fingerprint());

    sender.ask().await;
    let (receiver_proved, (sender_proved, request)) =
        tokio::join!(sender.answer("123456"), challenge(&mut receiver, "123456"));
    assert!(sender_proved && receiver_proved);
    assert!(request.via_feed, "{}", request.peer);

    // Close to the 16 KiB which the protocol allows for an SDP.
    let sdp = format!("v=0\r\n{}", "a=x\r\n".repeat(3200));
    sender
        .send(SignalingMessage::SdpOffer { sdp: sdp.clone() })
        .await;
    let offer = receiver.next("the offer").await;
    assert!(matches!(offer.message, SignalingMessage::SdpOffer { sdp: got } if got == sdp));
    request
        .reply
        .send(SignalingMessage::SdpAnswer { sdp: sdp.clone() });
    let answer = sender.next("the answer").await;
    assert!(matches!(answer, SignalingMessage::SdpAnswer { sdp: got } if got == sdp));

    // The sender stops, and nothing is left at the relay or at the receiver.
    drop(sender);
    relay
        .wait_for("connections are left", |s| s.connections + s.pipes == 0)
        .await;
    timeout(STEP, async {
        while request.reply.is_connected() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the receiver still thinks the sender is there");
}

#[tokio::test]
async fn a_wrong_code_fails_on_both_ends() {
    let relay = TestRelay::start(|_| {}).await;
    let mut receiver = Receiver::start(|server| server).await;
    let id = receiver.park(&relay).await;
    let mut sender = Sender::connect(&relay, &id).await;
    sender.ask().await;
    let (receiver_proved, (sender_proved, _)) =
        tokio::join!(sender.answer("654321"), challenge(&mut receiver, "123456"));
    assert!(!sender_proved && !receiver_proved);
}

/// A relay which does not copy bytes but ends TLS itself, with its own certificate,
/// and speaks to the real receiver as if it were the sender. It passes on every
/// message unchanged and both people use the right code. The proofs must still fail,
/// because they include the certificate each end saw.
#[tokio::test]
async fn a_relay_with_its_own_certificate_fails_the_proof() {
    let relay = TestRelay::start(|_| {}).await;
    let mut receiver = Receiver::start(|server| server).await;
    let mut middle = Receiver::start(|server| server).await;
    let real_id = receiver.park(&relay).await;
    let false_id = middle.park(&relay).await;

    let mut sender = Sender::connect(&relay, &false_id).await;
    let mut to_receiver = Sender::connect(&relay, &real_id).await;
    assert_ne!(sender.fingerprint, receiver.certs.fingerprint());

    tokio::spawn(async move {
        let first = middle.next("the request").await;
        let reply = first.reply;
        to_receiver.send(first.message).await;
        loop {
            tokio::select! {
                Some(message) = middle.inbox.recv() => to_receiver.send(message.message).await,
                Some(message) = to_receiver.from.recv() => { reply.send(message); }
                else => return,
            }
        }
    });

    sender.ask().await;
    let (receiver_proved, (sender_proved, _)) =
        tokio::join!(sender.answer("123456"), challenge(&mut receiver, "123456"));
    assert!(!sender_proved, "the receiver would let the middleman in");
    assert!(!receiver_proved, "the sender would trust the middleman");
}

/// The bug to avoid: a quiet but healthy session closed by somebody's idle timer.
#[tokio::test]
async fn a_quiet_pipe_outlives_all_idle_timeouts_while_pings_flow() {
    const IDLE: Duration = Duration::from_secs(1);
    let relay = TestRelay::start(|c| c.idle_timeout = IDLE).await;
    let mut receiver =
        Receiver::start(|server| server.with_timers_for_test(Duration::from_millis(100), IDLE))
            .await;
    let id = receiver.park(&relay).await;
    let mut sender = Sender::connect(&relay, &id).await;
    sender.ask().await;
    let request = receiver.next("the request").await;

    tokio::time::sleep(IDLE * 2 + IDLE / 2).await;

    assert!(request.reply.send(SignalingMessage::IceComplete));
    assert!(matches!(
        sender.next("a message after the quiet time").await,
        SignalingMessage::IceComplete
    ));
}
