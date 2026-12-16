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
    // The accept says whether this machine can carry data channels, so that
    // the sender never offers a data section to a receiver that cannot.
    let Ok(SignalingMessage::SessionAccept { data_channels, .. }) = rx.try_recv() else {
        panic!("expected a session accept");
    };
    assert_eq!(data_channels, openplay_pipeline::data_channels_available());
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

/// The sender chooses its own id, so a sender which claims a saved device's id
/// (and passes Allow and the code) must not replace that device's secret.
#[test]
fn a_saved_device_is_never_overwritten_by_a_new_pairing() {
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "the-real-secret")
        .unwrap();

    let (_rx, new_secret) = pair(&mut session, None, true);

    assert_ne!(new_secret, "the-real-secret");
    assert_eq!(
        session.security.paired.secret("sender-1").as_deref(),
        Some("the-real-secret"),
        "the saved secret must survive"
    );
    assert_eq!(session.security.paired.count(), 1);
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

/// A WebRTC "disconnected" is often a short Wi-Fi blip, so the tile waits a
/// while for it to come back, and ends only if it does not.
#[test]
fn a_dropped_media_link_gets_a_grace_period_then_ends() {
    let mut session = loop_under_test();
    let _kept = join(&mut session, 1);
    let id = ConnectionId::for_test(1);

    session.handle_webrtc_event(id, WebRtcEvent::Disconnected);
    session.drop_dead_connections();
    assert_eq!(session.active.len(), 1, "a fresh drop is waited out");

    // The link comes back: the drop is forgotten.
    session.handle_webrtc_event(id, WebRtcEvent::Connected);
    assert!(session.active[0].disconnected_since.is_none());

    // It drops again and does not recover within the grace time.
    session.handle_webrtc_event(id, WebRtcEvent::Disconnected);
    session.active[0].disconnected_since =
        Some(std::time::Instant::now() - LINK_GRACE - std::time::Duration::from_secs(1));
    session.drop_dead_connections();
    assert!(
        session.active.is_empty(),
        "a link which stays down ends the tile"
    );
}

fn request_from(
    session: &mut SessionLoop,
    number: u64,
    message: SignalingMessage,
) -> (ConnectionHandle, mpsc::Receiver<SignalingMessage>) {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(number);
    let (reply, rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(message, &reply, id), &webrtc_tx);
    (reply, rx)
}

fn remembered_request() -> SignalingMessage {
    let mut message = request("Alice");
    if let SignalingMessage::SessionRequest { paired, .. } = &mut message {
        *paired = true;
    }
    message
}

fn is_reject(rx: &mut mpsc::Receiver<SignalingMessage>, expected: RejectReason) -> bool {
    matches!(rx.try_recv(), Ok(SignalingMessage::SessionReject { reason }) if reason == expected)
}

#[test]
fn a_version_mismatch_is_rejected_without_a_prompt() {
    let mut session = loop_under_test();
    let mut message = request("Alice");
    if let SignalingMessage::SessionRequest {
        protocol_version, ..
    } = &mut message
    {
        *protocol_version = PROTOCOL_VERSION + 1;
    }
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::VersionMismatch));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
}

#[test]
fn a_sender_without_h264_is_rejected_without_a_prompt() {
    let mut session = loop_under_test();
    let mut message = request("Alice");
    if let SignalingMessage::SessionRequest { capabilities, .. } = &mut message {
        capabilities.video_codecs = vec!["vp8".to_string()];
    }
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::NoCompatibleCodecs));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
}

/// Deny ends the request, closes the connection, and the same address gets no new
/// prompt for a while. Without the cooldown the sender asks again at once.
#[test]
fn deny_closes_the_connection_and_the_source_waits() {
    let mut session = loop_under_test();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, request("Alice"));
    session.handle_decision(Decision {
        connection: ConnectionId::for_test(CONNECTION),
        accept: false,
        remember: false,
    });
    assert!(is_reject(&mut rx, RejectReason::Denied));
    assert!(reply.close_requested());
    assert_eq!(status_of(&session), Status::Waiting);

    let (again, mut again_rx) = request_from(&mut session, 8, request("Alice"));
    assert!(is_reject(&mut again_rx, RejectReason::Busy));
    assert!(again.close_requested());
    assert!(session.pending.is_empty(), "no prompt may appear");
    assert_eq!(status_of(&session), Status::Waiting);
}

#[test]
fn a_wrong_code_also_starts_the_cooldown() {
    let mut session = loop_under_test();
    let _ = pair(&mut session, Some("not-it"), false);
    let (_reply, mut rx) = request_from(&mut session, 9, request("Alice"));
    assert!(is_reject(&mut rx, RejectReason::Busy));
    assert!(session.pending.is_empty());
}

#[test]
fn the_cooldown_doubles_and_the_table_stays_small() {
    let mut session = loop_under_test();
    let ip: IpAddr = "192.0.2.1".parse().unwrap();
    session.start_cooldown(ip);
    assert_eq!(session.cooldowns[&ip].delay.as_secs(), 10);
    session.start_cooldown(ip);
    assert_eq!(session.cooldowns[&ip].delay.as_secs(), 20);
    for _ in 0..10 {
        session.start_cooldown(ip);
    }
    assert_eq!(session.cooldowns[&ip].delay.as_secs(), 120);
    for n in 0..200u32 {
        session.start_cooldown(IpAddr::from([10, 0, (n >> 8) as u8, n as u8]));
    }
    assert!(session.cooldowns.len() <= 64);
}

#[test]
fn a_remembered_sender_with_a_wrong_proof_is_rejected() {
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, remembered_request());
    allow(&mut session, false);
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::AuthChallenge { .. })
    ));
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let answer = SignalingMessage::AuthResponse {
        nonce: "mine".to_string(),
        proof: "wrong".to_string(),
    };
    let id = ConnectionId::for_test(CONNECTION);
    session.handle_message(incoming(answer, &reply, id), &webrtc_tx);

    assert!(is_reject(&mut rx, RejectReason::NotPaired));
    assert!(session.active.is_empty());
    assert!(session.pending.is_empty());
}

/// Earlier a stray code answer swapped the stage of a remembered sender for
/// `Consent` and left a prompt nobody could see, which then said `Busy` to all.
#[test]
fn a_stray_code_answer_does_not_downgrade_a_remembered_sender() {
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, remembered_request());
    allow(&mut session, false);
    let Ok(SignalingMessage::AuthChallenge { nonce }) = rx.try_recv() else {
        panic!("expected an authentication challenge");
    };
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let stray = SignalingMessage::PairingResponse {
        sender_pub_ecdh: "x".to_string(),
        pin_proof: "y".to_string(),
    };
    session.handle_message(incoming(stray, &reply, id), &webrtc_tx);

    assert!(matches!(
        session.pending[&id].stage,
        Stage::Remembered { .. }
    ));
    let answer = SignalingMessage::AuthResponse {
        nonce: "mine".to_string(),
        proof: pairing::auth_proof("secret", Side::Sender, &nonce, "mine", FINGERPRINT),
    };
    session.handle_message(incoming(answer, &reply, id), &webrtc_tx);
    assert!(!session.active.is_empty());
}

#[test]
fn a_code_answer_from_another_connection_is_ignored() {
    let mut session = loop_under_test();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, request("Alice"));
    allow(&mut session, false);
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::PairingChallenge { .. })
    ));
    let code = shown_code(&session);

    let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
    let (_, receiver_message) = CodeExchange::start(Side::Receiver, &code, FINGERPRINT);
    let key = exchange.finish(&receiver_message).unwrap();
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: key.proof(Side::Sender),
    };
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let other = ConnectionId::for_test(99);
    let (other_reply, mut other_rx) = ConnectionHandle::for_test(other, 8);
    session.handle_message(incoming(answer, &other_reply, other), &webrtc_tx);

    assert!(session.active.is_empty());
    assert!(other_rx.try_recv().is_err());
    assert!(session
        .pending
        .contains_key(&ConnectionId::for_test(CONNECTION)));
    assert!(matches!(status_of(&session), Status::ShowingCode { .. }));
    drop(reply);
}

#[test]
fn session_end_from_another_connection_is_ignored() {
    let mut session = loop_under_test();
    let _kept = join(&mut session, 1);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let other = ConnectionId::for_test(2);
    let (other_reply, _other_rx) = ConnectionHandle::for_test(other, 8);
    let end = SignalingMessage::SessionEnd {
        reason: SessionEndReason::UserStopped,
    };
    session.handle_message(incoming(end, &other_reply, other), &webrtc_tx);
    assert_eq!(session.active.len(), 1);
}

#[test]
fn ending_a_session_closes_its_connection() {
    let mut session = loop_under_test();
    let _kept = join(&mut session, 1);
    let reply = session.active[0].reply.clone();
    assert!(!reply.close_requested());
    session.tear_down(ConnectionId::for_test(1), SessionEndReason::UserStopped);
    assert!(reply.close_requested());
}

/// A second request while the code is on screen must not rename the prompt, and
/// must not restart the exchange.
#[test]
fn a_repeated_request_while_the_code_is_shown_changes_nothing() {
    let mut session = loop_under_test();
    let (reply, _rx) = request_from(&mut session, CONNECTION, request("Alice"));
    allow(&mut session, false);
    let before = status_of(&session);

    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    session.handle_message(incoming(request("Mallory"), &reply, id), &webrtc_tx);

    assert_eq!(status_of(&session), before);
    assert_eq!(session.pending[&id].display_name, "Alice");
    assert!(matches!(session.pending[&id].stage, Stage::Code(_)));
}

#[test]
fn a_repeated_request_cannot_rename_the_prompt() {
    let mut session = loop_under_test();
    let (reply, _rx) = request_from(&mut session, CONNECTION, request("Alice"));
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    session.handle_message(incoming(request("Mallory"), &reply, id), &webrtc_tx);
    assert_eq!(session.pending[&id].display_name, "Alice");
}

#[test]
fn a_full_receiver_with_a_prompt_pending_keeps_the_prompt() {
    let mut session = loop_under_test();
    session.config.max_screens = 2;
    let _first = join(&mut session, 1);
    let (_second, _second_rx) = request_from(&mut session, 2, request("Asking"));
    let asking = status_of(&session);

    let (_third, mut third_rx) = request_from(&mut session, 3, request("Late"));
    assert!(is_reject(&mut third_rx, RejectReason::Busy));
    assert_eq!(status_of(&session), asking);

    // Now the screen is full too.
    session.config.max_screens = 1;
    let (_fourth, mut fourth_rx) = request_from(&mut session, 4, request("Later"));
    assert!(is_reject(&mut fourth_rx, RejectReason::Busy));
    assert_eq!(status_of(&session), asking);
}

/// A repeated request that changes the name, the sender id and the `paired`
/// flag at once. It must change none of them: the identity the person is
/// approving is the first request's.
fn mallory_request() -> SignalingMessage {
    SignalingMessage::SessionRequest {
        display_name: "Mallory".to_string(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities::default(),
        sender_id: "sender-evil".to_string(),
        paired: true,
    }
}

#[test]
fn a_repeated_request_cannot_change_the_sender_id_or_remembered_flag() {
    let mut session = loop_under_test();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, request("Alice"));
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    session.handle_message(incoming(mallory_request(), &reply, id), &webrtc_tx);

    let pending = &session.pending[&id];
    assert_eq!(pending.display_name, "Alice");
    assert_eq!(pending.sender_id, "sender-1");
    assert!(!pending.paired);
    assert!(rx.try_recv().is_err(), "a repeat is dropped, not answered");
}

/// While the remembered-device proof is awaited the prompt is gone, but the
/// request is still pending: a repeat must not restart the stage or rename it.
#[test]
fn a_repeated_request_while_the_proof_is_awaited_changes_nothing() {
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let (reply, mut rx) = request_from(&mut session, CONNECTION, remembered_request());
    allow(&mut session, false);
    let Ok(SignalingMessage::AuthChallenge { nonce }) = rx.try_recv() else {
        panic!("expected an authentication challenge");
    };

    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    session.handle_message(incoming(mallory_request(), &reply, id), &webrtc_tx);

    let pending = &session.pending[&id];
    assert_eq!(pending.display_name, "Alice");
    assert_eq!(pending.sender_id, "sender-1");
    match &pending.stage {
        Stage::Remembered { nonce: kept, .. } => assert_eq!(*kept, nonce, "same challenge"),
        _ => panic!("the stage must still be the remembered-device check"),
    }
    assert!(rx.try_recv().is_err(), "no new challenge was sent");
}

/// Once a sender is on screen, a repeat on its connection must not rename its
/// tile or raise a new prompt.
#[test]
fn a_request_from_a_sender_already_on_screen_does_not_rename_it() {
    let mut session = loop_under_test();
    let _rx = join(&mut session, 1);
    assert_eq!(session.active[0].display_name, "Guest");
    let before = status_of(&session);

    let id = ConnectionId::for_test(1);
    let (reply, mut reply_rx) = ConnectionHandle::for_test(id, 8);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    session.handle_message(incoming(mallory_request(), &reply, id), &webrtc_tx);

    assert_eq!(session.active.len(), 1);
    assert_eq!(session.active[0].display_name, "Guest");
    assert!(
        session.pending.is_empty(),
        "no prompt for a sender on screen"
    );
    assert_eq!(status_of(&session), before);
    assert!(reply_rx.try_recv().is_err());
}

// ── Abilities (protocol v3) ──

use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage};

fn ability(kind: &str, action: AbilityAction) -> SignalingMessage {
    SignalingMessage::Ability(AbilityMessage::new(kind, action))
}

/// Empties the replies queued so far (the pairing confirm and the accept).
fn drain(rx: &mut mpsc::Receiver<SignalingMessage>) {
    while rx.try_recv().is_ok() {}
}

/// Sends `message` on the connection of the session made by `join(.., 1)`.
fn send_as_owner(session: &mut SessionLoop, message: SignalingMessage) {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let reply = session.active[0].reply.clone();
    session.handle_message(
        incoming(message, &reply, ConnectionId::for_test(1)),
        &webrtc_tx,
    );
}

/// No ability is wired yet, so an approved sender is told so at once. Without
/// an answer it would wait for a prompt that never comes.
#[test]
fn an_approved_sender_asking_for_an_ability_is_told_it_is_unsupported() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);

    for kind in ["files", "clipboard", "something_from_a_newer_version"] {
        send_as_owner(&mut session, ability(kind, AbilityAction::Request));
        assert_eq!(
            rx.try_recv().ok(),
            Some(ability(
                kind,
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Unsupported
                }
            )),
            "{kind}"
        );
    }
    assert_eq!(session.active.len(), 1, "asking must not end the cast");
}

/// Only a request is answered. Answering a grant, deny or stop would let two
/// builds bounce messages off each other.
#[test]
fn ability_messages_other_than_a_request_get_no_answer() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);

    for action in [
        AbilityAction::Grant,
        AbilityAction::Stop,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Busy,
        },
    ] {
        send_as_owner(&mut session, ability("files", action));
        assert!(rx.try_recv().is_err());
    }
}

/// An ability needs an approved session first. A connection that has none, or
/// whose prompt is still on screen, gets no answer at all.
#[test]
fn an_ability_request_without_an_approved_session_gets_nothing() {
    let mut session = loop_under_test();

    // A stranger who never asked to cast.
    let (_reply, mut rx) = request_from(&mut session, 7, ability("files", AbilityAction::Request));
    assert!(rx.try_recv().is_err());

    // A sender whose Allow prompt is still up.
    let (reply, mut rx) = request_from(&mut session, 8, request("Alice"));
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    session.handle_message(
        incoming(
            ability("input", AbilityAction::Request),
            &reply,
            ConnectionId::for_test(8),
        ),
        &webrtc_tx,
    );
    assert!(rx.try_recv().is_err());
    assert!(session.active.is_empty());
    assert!(matches!(status_of(&session), Status::PendingConsent { .. }));
}

/// A sender built before data channels (protocol 2) sends this exact request.
/// It must still parse here, and be refused by number, so that sender shows
/// "update both ends" and does not wait for a prompt.
#[test]
fn a_protocol_2_sender_is_refused_by_version_without_a_prompt() {
    let v2_request = r#"{
        "type": "session_request",
        "sender_id": "3f6c2b1e-8a4d-4c57-9e0b-5d2a7c1f9b34",
        "display_name": "Office laptop",
        "protocol_version": 2,
        "capabilities": {
            "video_codecs": ["h264"],
            "audio_codecs": ["opus"],
            "max_resolution": null,
            "max_framerate": 60,
            "supports_cursor": true
        },
        "paired": false
    }"#;
    let message: SignalingMessage = serde_json::from_str(v2_request).expect("still parses");
    message.validate().expect("still valid");

    let mut session = loop_under_test();
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::VersionMismatch));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
}

/// Captions hang off a tile, and a tile exists only after Allow and the code.
/// A sender still at the prompt has no tile, so no tap and no engine call; an
/// approved one whose pipeline does not exist yet has a tile with no sound, and
/// is refused too.
#[cfg(feature = "captions")]
#[test]
fn a_sender_not_yet_let_in_has_no_caption_tap_and_no_engine_call() {
    use crate::captions::{CaptionHub, CaptionProvider, CaptionUnavailable, EnableError};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counting(Arc<AtomicUsize>);
    impl CaptionProvider for Counting {
        fn start(&self) -> Result<Box<dyn openplay_captions::CaptionEngine>, CaptionUnavailable> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(CaptionUnavailable)
        }
    }

    let starts = Arc::new(AtomicUsize::new(0));
    let mut hub = CaptionHub::new(Arc::new(Counting(Arc::clone(&starts))), Arc::new(|| {}));
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
    // At the prompt: nothing on screen for the hub to be given.
    assert!(session.tiles.lock().unwrap().is_empty());
    hub.sync(&session.tiles.lock().unwrap());

    let mut approved = loop_under_test();
    let _kept = join(&mut approved, 2);
    let tiles = approved.tiles.lock().unwrap().clone();
    assert_eq!(tiles.len(), 1);
    assert!(tiles[0].audio.is_none());
    assert_eq!(hub.enable(&tiles[0]), Err(EnableError::NoSound));
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(starts.load(Ordering::SeqCst), 0);
}
