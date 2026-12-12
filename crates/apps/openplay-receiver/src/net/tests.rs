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

    assert!(session.active.is_empty());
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
    assert!(!session.active.is_empty());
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
    assert!(session.active.is_empty());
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
    assert!(!session.active.is_empty());
}

/// Lets one more sender in through both gates, on connection `number`.
fn join(session: &mut SessionLoop, number: u64) -> mpsc::Receiver<SignalingMessage> {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(number);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Guest"), &reply, id), &webrtc_tx);
    session.handle_decision(Decision {
        connection: id,
        accept: true,
        remember: false,
    });
    let Ok(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = rx.try_recv() else {
        panic!("expected a pairing challenge");
    };
    let (exchange, message) = CodeExchange::start(Side::Sender, &shown_code(session), FINGERPRINT);
    let key = exchange.finish(&receiver_pub_ecdh).unwrap();
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: key.proof(Side::Sender),
    };
    session.handle_message(incoming(answer, &reply, id), &webrtc_tx);
    std::mem::forget(reply);
    rx
}

#[test]
fn several_senders_share_the_screen_up_to_the_limit() {
    let mut session = loop_under_test();
    session.config.max_screens = 3;
    let _kept: Vec<_> = (1..=3).map(|n| join(&mut session, n)).collect();
    assert_eq!(session.tiles.lock().unwrap().len(), 3);

    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(4);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Late"), &reply, id), &webrtc_tx);
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::SessionReject {
            reason: RejectReason::Busy
        })
    ));
    assert_eq!(status_of(&session), Status::Waiting);
}

#[test]
fn one_sender_leaving_keeps_the_others_and_the_prompt() {
    let mut session = loop_under_test();
    let _first = join(&mut session, 1);
    let _second = join(&mut session, 2);

    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(3);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Asking"), &reply, id), &webrtc_tx);

    session.tear_down(ConnectionId::for_test(1), SessionEndReason::UserStopped);

    assert_eq!(session.active.len(), 1);
    assert_eq!(
        status_of(&session),
        Status::PendingConsent {
            sender_name: "Asking".to_string(),
            connection: id,
        }
    );
}
