//! Tests of the session loop without a socket: the Allow prompt and the code,
//! remembered senders, several senders at once, the files and clipboard
//! questions and their channels, and senders that come through a relay.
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
        files_only: false,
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
        via_feed: false,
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
            via_relay: false,
            files_only: false,
        },
        "the prompt must still name the sender the user is looking at"
    );
    assert!(matches!(
        second_rx.try_recv(),
        Ok(SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: None,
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
            via_relay: false,
            files_only: false,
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
            via_relay: false,
            files_only: false,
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
            reason: RejectReason::WrongCode,
            wait_secs: None,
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
            reason: RejectReason::Busy,
            wait_secs: None,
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
            via_relay: false,
            files_only: false,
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
    matches!(rx.try_recv(), Ok(SignalingMessage::SessionReject { reason, .. }) if reason == expected)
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
    assert!(session.version_refused.lock().unwrap().is_none());
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::VersionMismatch));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
    // The window is told, so it can say why nothing came up (#229).
    assert!(session.version_refused.lock().unwrap().is_some());
}

/// The window's note about another version (#229) lasts [`VERSION_NOTE`] and
/// then goes away by itself.
#[test]
fn the_note_about_another_version_expires() {
    let (net, _sent) = NetHandle::for_test(SharedClipboardView::default());
    assert!(!net.refused_other_version());

    let now = std::time::Instant::now();
    *net.version_refused.lock().unwrap() = Some(now);
    assert!(net.refused_other_version());

    // A fresh machine's clock may be younger than the note; then skip the rest.
    if let Some(long_ago) = now.checked_sub(VERSION_NOTE) {
        *net.version_refused.lock().unwrap() = Some(long_ago);
        assert!(!net.refused_other_version());
    }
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
    // Not a version refusal: the window's note about versions stays off.
    assert!(session.version_refused.lock().unwrap().is_none());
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

/// A try during the wait is told how long is left, in whole seconds rounded up,
/// and still gets no prompt. The wait itself is not changed by the try.
#[test]
fn a_try_during_the_wait_is_told_how_long_and_gets_no_prompt() {
    use std::time::{Duration, Instant};
    let mut session = loop_under_test();
    let (_reply, mut rx) = request_from(&mut session, CONNECTION, request("Alice"));
    session.handle_decision(Decision {
        connection: ConnectionId::for_test(CONNECTION),
        accept: false,
        remember: false,
    });
    assert!(is_reject(&mut rx, RejectReason::Denied));
    let ip = *session.cooldowns.keys().next().expect("the source waits");
    let until = session.cooldowns[&ip].until;

    // The first wait is 10 s, and a little of it is gone: 9.9 s is told as 10.
    let (again, mut again_rx) = request_from(&mut session, 8, request("Alice"));
    assert_eq!(
        again_rx.try_recv().ok(),
        Some(SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: Some(10),
        })
    );
    assert!(again.close_requested());
    assert!(session.pending.is_empty(), "no prompt may appear");
    assert_eq!(status_of(&session), Status::Waiting);
    assert_eq!(
        session.cooldowns[&ip].until, until,
        "asking changes no wait"
    );
    assert_eq!(session.cooldowns[&ip].delay.as_secs(), 10);

    // 39.2 s left is told as 40, never as 39.
    session.cooldowns.get_mut(&ip).unwrap().until = Instant::now() + Duration::from_millis(39_200);
    let (_reply, mut rx) = request_from(&mut session, 9, request("Alice"));
    assert_eq!(
        rx.try_recv().ok(),
        Some(SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: Some(40),
        })
    );
    assert!(session.pending.is_empty(), "no prompt may appear");
}

/// Only the address that waits is told a number, and only about itself.
#[test]
fn the_wait_is_told_to_nobody_else_and_not_after_it_is_over() {
    use std::time::{Duration, Instant};
    let mut session = loop_under_test();
    let waiting: IpAddr = "192.0.2.1".parse().unwrap();
    let other: IpAddr = "192.0.2.2".parse().unwrap();
    session.start_cooldown(waiting);
    assert_eq!(session.cooldown_left(waiting), Some(10));
    assert_eq!(session.cooldown_left(other), None);

    // The longest wait is told whole, and is the most a sender shows.
    for _ in 0..10 {
        session.start_cooldown(waiting);
    }
    assert_eq!(session.cooldown_left(waiting), Some(MAX_WAIT_SECS));

    // A wait that is over is not a wait of 0 s.
    if let Some(past) = Instant::now().checked_sub(Duration::from_millis(1)) {
        session.cooldowns.get_mut(&waiting).unwrap().until = past;
        assert_eq!(session.cooldown_left(waiting), None);
    }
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
        files_only: false,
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

/// Quick Send, Shared Clipboard, Pick Up, touch control, Camera Link and Notice
/// Sync are wired (the last three are refused as unsupported where the system has
/// no backend). An approved sender asking for any other ability is told so at
/// once. Without an answer it would wait for a prompt
/// that never comes.
#[test]
fn an_approved_sender_asking_for_an_ability_is_told_it_is_unsupported() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);

    for kind in [
        "remote_view",
        "second_screen",
        "something_from_a_newer_version",
    ] {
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
    assert!(session.version_refused.lock().unwrap().is_none());
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::VersionMismatch));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
    // The window is told, so it can say why nothing came up (#229).
    assert!(session.version_refused.lock().unwrap().is_some());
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

// ── Quick Send: the files permission and a transfer (#96) ──

use super::files::{Frames, Rules, Transfer, TransferCommand};
use openplay_abilities::quick_send::{
    Channel, ChannelError, Limits, QuickSend, SendPlan, Sender, SenderEvent,
};
use openplay_abilities::{Abilities, Ability, Scope};
use std::sync::atomic::Ordering;

fn files_view(session: &SessionLoop) -> FilesView {
    session.files.view.lock().unwrap().clone()
}

fn files_request() -> SignalingMessage {
    ability("files", AbilityAction::Request)
}

fn files_answer(action: AbilityAction) -> Option<SignalingMessage> {
    Some(ability("files", action))
}

/// The prompt id of the files question on screen.
fn files_prompt(session: &SessionLoop) -> openplay_abilities::PromptId {
    files_view(session).ask.expect("a files question").prompt
}

/// Answers the files question on screen.
fn answer_files(session: &mut SessionLoop, connection: ConnectionId, allow: bool) {
    let prompt = files_prompt(session);
    session.handle_files_decision(connection, prompt, allow);
}

/// The accept rule's flag for connection 1, as `handle_offer` takes it.
fn files_flag(session: &mut SessionLoop) -> Arc<std::sync::atomic::AtomicBool> {
    session.files_allowed_flag(ConnectionId::for_test(1))
}

/// Asking is not being allowed: a person must press Allow, and until then
/// the sender has no answer and its `files` channel would be closed.
#[test]
fn a_files_request_waits_for_a_person_and_allow_grants_it() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = files_flag(&mut session);

    send_as_owner(&mut session, files_request());
    assert!(rx.try_recv().is_err(), "no answer before a person decides");
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(
        files_view(&session).ask,
        Some(FilesAsk {
            connection: id,
            sender_name: "Guest".to_string(),
            prompt: files_prompt(&session),
        })
    );
    // The cast prompt's own status is untouched by a files question.
    assert_eq!(status_of(&session), Status::Waiting);

    // Asking again while the question is open changes nothing.
    send_as_owner(&mut session, files_request());
    assert!(rx.try_recv().is_err());

    let prompt = files_prompt(&session);
    session.handle_files_decision(id, prompt, true);
    assert_eq!(rx.try_recv().ok(), files_answer(AbilityAction::Grant));
    assert!(flag.load(Ordering::SeqCst));
    assert_eq!(files_view(&session).ask, None);

    // A second answer to the same question does nothing.
    session.handle_files_decision(id, prompt, false);
    assert!(rx.try_recv().is_err());
    assert!(flag.load(Ordering::SeqCst));

    // Asking after a yes is answered yes, with no new question.
    send_as_owner(&mut session, files_request());
    assert_eq!(rx.try_recv().ok(), files_answer(AbilityAction::Grant));
    assert_eq!(files_view(&session).ask, None);
    assert_eq!(session.active.len(), 1, "the cast carries on throughout");
}

#[test]
fn deny_tells_the_sender_and_grants_nothing() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let flag = files_flag(&mut session);

    send_as_owner(&mut session, files_request());
    answer_files(&mut session, ConnectionId::for_test(1), false);
    assert_eq!(
        rx.try_recv().ok(),
        files_answer(AbilityAction::Deny {
            reason: AbilityDenyReason::Denied
        })
    );
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(files_view(&session).ask, None);
    assert_eq!(
        session.active.len(),
        1,
        "a no to files does not end the cast"
    );

    // A no stands for the rest of the cast. Asking again is answered at once
    // and puts no question back on screen, however often it is tried.
    for _ in 0..3 {
        send_as_owner(&mut session, files_request());
        assert_eq!(
            rx.try_recv().ok(),
            files_answer(AbilityAction::Deny {
                reason: AbilityDenyReason::Denied
            })
        );
        assert_eq!(files_view(&session).ask, None);
    }
    assert!(!flag.load(Ordering::SeqCst));
}

/// An answer names one question. A click made for an earlier one, from the
/// same connection, must not answer the question which followed it.
#[test]
fn an_answer_to_an_earlier_files_question_grants_nothing() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = files_flag(&mut session);

    send_as_owner(&mut session, files_request());
    let earlier = files_prompt(&session);
    send_as_owner(&mut session, ability("files", AbilityAction::Stop));
    send_as_owner(&mut session, files_request());
    drain(&mut rx);

    session.handle_files_decision(id, earlier, true);
    assert!(rx.try_recv().is_err());
    assert!(!flag.load(Ordering::SeqCst));
    assert_ne!(files_prompt(&session), earlier);
}

/// Two devices may send files. While the first one's offer waits for an
/// answer, the second one's failed attempt must not take its place on screen.
#[test]
fn another_devices_failure_does_not_replace_the_offer_on_screen() {
    let view = SharedFiles::default();
    let transfer = |number: u64| Transfer {
        connection: ConnectionId::for_test(number),
        sender_name: format!("Device {number}"),
        folder: std::env::temp_dir(),
        rules: Arc::new(Rules {
            abilities: Mutex::new(Abilities::new(security().paired)),
            transfers: Mutex::new(QuickSend::new(Limits::default())),
        }),
        view: Arc::clone(&view),
        started: std::time::Instant::now(),
    };
    let offered = TransferStage::Offered {
        offer: 1,
        names: vec![("a.txt".to_string(), 1)],
        count: 1,
        total: 1,
    };
    let ended = || TransferStage::Ended {
        text: "busy".to_string(),
    };
    let shown = || view.lock().unwrap().transfer.clone().unwrap();

    transfer(1).show(offered.clone());
    transfer(2).show(ended());
    assert_eq!(shown().connection, ConnectionId::for_test(1));
    assert_eq!(shown().stage, offered);

    // The same while the first is receiving.
    transfer(1).show(TransferStage::Receiving {
        written: 1,
        total: 2,
    });
    transfer(2).show(ended());
    assert_eq!(shown().connection, ConnectionId::for_test(1));

    // Once the first is over, the second may show its own.
    transfer(1).show(TransferStage::Saved {
        count: 1,
        folder: "Downloads".to_string(),
    });
    transfer(2).show(ended());
    assert_eq!(shown().connection, ConnectionId::for_test(2));
}

/// One question at a time. A second device is told "busy" and the question
/// on screen still names the first.
#[test]
fn a_second_device_cannot_replace_the_files_question_on_screen() {
    let mut session = loop_under_test();
    let mut first = join(&mut session, 1);
    let mut second = join(&mut session, 2);
    drain(&mut first);
    drain(&mut second);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();

    send_as_owner(&mut session, files_request());
    let second_reply = session.active[1].reply.clone();
    session.handle_message(
        incoming(files_request(), &second_reply, ConnectionId::for_test(2)),
        &webrtc_tx,
    );

    assert_eq!(
        second.try_recv().ok(),
        files_answer(AbilityAction::Deny {
            reason: AbilityDenyReason::Busy
        })
    );
    assert_eq!(
        files_view(&session).ask.map(|a| a.connection),
        Some(ConnectionId::for_test(1))
    );
    // An answer aimed at the second device does not answer the first's question.
    let prompt = files_prompt(&session);
    session.handle_files_decision(ConnectionId::for_test(2), prompt, true);
    assert!(first.try_recv().is_err());
    assert!(files_view(&session).ask.is_some());
}

/// A yes belongs to one approved connection and ends with it.
#[test]
fn the_files_permission_ends_with_the_session_and_with_stop() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = files_flag(&mut session);
    let granted = |session: &SessionLoop| {
        session
            .files
            .rules
            .abilities
            .lock()
            .unwrap()
            .is_granted(&id.to_string(), Ability::Files)
    };

    send_as_owner(&mut session, files_request());
    answer_files(&mut session, id, true);
    drain(&mut rx);
    assert!(granted(&session) && flag.load(Ordering::SeqCst));

    // The sender itself says stop.
    send_as_owner(&mut session, ability("files", AbilityAction::Stop));
    assert!(!granted(&session) && !flag.load(Ordering::SeqCst));

    // Granted again, then the session ends.
    send_as_owner(&mut session, files_request());
    answer_files(&mut session, id, true);
    assert!(granted(&session));
    session.tear_down(id, SessionEndReason::UserStopped);
    assert!(!granted(&session) && !flag.load(Ordering::SeqCst));
    assert!(session.files.links.is_empty());
}

/// Stop pressed on the receiver: the sender is told, the cast carries on, and
/// the sender cannot put the question straight back on screen.
#[test]
fn stop_on_the_receiver_is_not_followed_by_the_same_question() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = files_flag(&mut session);

    send_as_owner(&mut session, files_request());
    answer_files(&mut session, id, true);
    drain(&mut rx);
    assert!(flag.load(Ordering::SeqCst));

    session.stop_files_and_tell(id);
    assert_eq!(rx.try_recv().ok(), files_answer(AbilityAction::Stop));
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(session.active.len(), 1);

    // Asking again gets a refusal, and nothing appears on screen.
    send_as_owner(&mut session, files_request());
    assert!(files_view(&session).ask.is_none());
    assert!(matches!(
        rx.try_recv().ok(),
        Some(SignalingMessage::Ability { .. })
    ));
    assert!(!flag.load(Ordering::SeqCst));
}

/// A question whose sender left must not stay on screen, or keep everyone
/// else on "busy".
#[test]
fn a_files_question_goes_when_its_sender_leaves() {
    let mut session = loop_under_test();
    let mut first = join(&mut session, 1);
    let mut second = join(&mut session, 2);
    drain(&mut first);
    drain(&mut second);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();

    send_as_owner(&mut session, files_request());
    session.tear_down(ConnectionId::for_test(1), SessionEndReason::UserStopped);
    assert_eq!(files_view(&session).ask, None);

    let second_reply = session.active[0].reply.clone();
    session.handle_message(
        incoming(files_request(), &second_reply, ConnectionId::for_test(2)),
        &webrtc_tx,
    );
    assert!(
        second.try_recv().is_err(),
        "the second device now gets its own question"
    );
    assert_eq!(
        files_view(&session).ask.map(|a| a.connection),
        Some(ConnectionId::for_test(2))
    );
}

// A transfer, with a real sending engine on the other end of a fake channel.

struct Wire(mpsc::UnboundedSender<Vec<u8>>);

impl Channel for Wire {
    fn send(&self, message: &[u8]) -> Result<(), ChannelError> {
        self.0
            .send(message.to_vec())
            .map_err(|_| ChannelError::Closed)
    }
}

impl Frames for mpsc::UnboundedReceiver<Vec<u8>> {
    async fn next(&mut self) -> Option<Vec<u8>> {
        self.recv().await
    }
}

/// One receiving transfer task and the handles a test drives it with.
struct Bench {
    view: SharedFiles,
    rules: Arc<Rules>,
    downloads: tempfile::TempDir,
    to_receiver: Option<mpsc::UnboundedSender<Vec<u8>>>,
    from_receiver: mpsc::UnboundedReceiver<Vec<u8>>,
    commands: Option<mpsc::UnboundedSender<TransferCommand>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
    /// The bytes of every frame `carry` gave the receiver.
    carried: usize,
}

fn bench(granted: bool) -> Bench {
    let id = ConnectionId::for_test(1);
    let mut abilities = Abilities::new(security().paired);
    if granted {
        let prompt = abilities
            .request(&id.to_string(), "Guest", Ability::Files, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
    }
    let rules = Arc::new(Rules {
        abilities: Mutex::new(abilities),
        transfers: Mutex::new(QuickSend::new(Limits::default())),
    });
    let view = SharedFiles::default();
    let downloads = tempfile::tempdir().unwrap();
    let (to_receiver, frames) = mpsc::unbounded_channel();
    let (wire, from_receiver) = mpsc::unbounded_channel();
    let (commands, commands_rx) = mpsc::unbounded_channel();
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let transfer = Transfer {
        connection: id,
        sender_name: "Guest".to_string(),
        folder: downloads.path().join("Downloads"),
        rules: Arc::clone(&rules),
        view: Arc::clone(&view),
        started: std::time::Instant::now(),
    };
    let on_close = Arc::clone(&closed);
    let task = tokio::spawn(transfer.run(Wire(wire), frames, commands_rx, move || {
        on_close.store(true, Ordering::SeqCst);
    }));
    Bench {
        view,
        rules,
        downloads,
        to_receiver: Some(to_receiver),
        from_receiver,
        commands: Some(commands),
        closed,
        task,
        carried: 0,
    }
}

impl Bench {
    /// The number of the offer on screen.
    fn offer(&self) -> u64 {
        match self.stage() {
            Some(TransferStage::Offered { offer, .. }) => offer,
            other => panic!("no offer on screen: {other:?}"),
        }
    }

    /// Accept or Decline, for the offer on screen.
    fn answer(&self, allow: bool) {
        self.command(TransferCommand::Decide {
            offer: self.offer(),
            allow,
        });
    }

    fn stage(&self) -> Option<TransferStage> {
        self.view.lock().unwrap().transfer.clone().map(|t| t.stage)
    }

    fn saved(&self) -> Vec<String> {
        let dir = self.downloads.path().join("Downloads");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Carries frames both ways until `until` says stop. Returns what the
    /// sending engine reported.
    async fn carry(
        &mut self,
        sender: &mut Sender,
        mut until: impl FnMut(&Bench, &[SenderEvent]) -> bool,
    ) -> Vec<SenderEvent> {
        let mut events = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !until(self, &events) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out at {:?}",
                self.stage()
            );
            loop {
                while let Some(frame) = sender.next_frame().unwrap() {
                    self.carried += frame.len();
                    if let Some(wire) = &self.to_receiver {
                        let _ = wire.send(frame);
                    }
                }
                // A sender that compresses hands out one block at a time.
                match sender.take_block() {
                    Some(block) => sender.block_ready(block.compress()),
                    None => break,
                }
            }
            while let Ok(frame) = self.from_receiver.try_recv() {
                match sender.on_frame(&frame) {
                    SenderEvent::Nothing => {}
                    event => events.push(event),
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        events
    }

    fn command(&self, command: TransferCommand) {
        self.commands.as_ref().unwrap().send(command).unwrap();
    }

    fn slot_is_free(&self) -> bool {
        !self.rules.transfers.lock().unwrap().is_busy()
    }
}

fn two_files() -> (tempfile::TempDir, SendPlan, Vec<u8>) {
    let source = tempfile::tempdir().unwrap();
    let big: Vec<u8> = (0..900_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(source.path().join("big.bin"), &big).unwrap();
    std::fs::write(source.path().join("note.txt"), b"hello").unwrap();
    let plan = SendPlan::from_paths(&[
        source.path().join("big.bin"),
        source.path().join("note.txt"),
    ])
    .unwrap();
    (source, plan, big)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_transfer_is_saved_and_shown_step_by_step() {
    let mut bench = bench(true);
    let (_source, plan, big) = two_files();
    let mut sender = Sender::new(plan);

    // The offer is shown, and nothing is written while nobody has answered.
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;
    let Some(TransferStage::Offered {
        names,
        count,
        total,
        ..
    }) = bench.stage()
    else {
        unreachable!()
    };
    assert_eq!(count, 2);
    assert_eq!(total, 900_005);
    assert_eq!(names[0], ("big.bin".to_string(), 900_000));
    assert!(bench.saved().is_empty());

    // An Accept for some other offer changes nothing.
    bench.command(TransferCommand::Decide {
        offer: bench.offer() + 1_000_000,
        allow: true,
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(matches!(bench.stage(), Some(TransferStage::Offered { .. })));
    assert!(bench.saved().is_empty());

    bench.answer(true);
    let events = bench
        .carry(&mut sender, |_, events| events.contains(&SenderEvent::Done))
        .await;
    assert_eq!(events, [SenderEvent::Accepted, SenderEvent::Done]);
    assert!(matches!(
        bench.stage(),
        Some(TransferStage::Saved { count: 2, .. })
    ));
    assert_eq!(bench.saved(), ["big.bin", "note.txt"]);
    let folder = bench.downloads.path().join("Downloads");
    assert_eq!(std::fs::read(folder.join("big.bin")).unwrap(), big);
    assert!(bench.slot_is_free());

    // The sender closes the channel; the task ends and the result stays shown.
    bench.to_receiver = None;
    (&mut bench.task).await.unwrap();
    assert!(matches!(bench.stage(), Some(TransferStage::Saved { .. })));
}

/// The receiver app agrees to compression when it is offered: a file of one
/// repeated line arrives whole from far fewer bytes than its size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compressed_transfer_is_agreed_and_takes_far_less_on_the_channel() {
    let mut bench = bench(true);
    let source = tempfile::tempdir().unwrap();
    let line = b"The quick brown fox jumps over the lazy dog, and again: 0123456789\n";
    let text: Vec<u8> = line.iter().copied().cycle().take(67 * 100_000).collect();
    std::fs::write(source.path().join("lines.txt"), &text).unwrap();
    let plan = SendPlan::from_paths(&[source.path().join("lines.txt")]).unwrap();
    let mut sender = Sender::compressing(plan);

    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;
    bench.answer(true);
    let events = bench
        .carry(&mut sender, |_, events| events.contains(&SenderEvent::Done))
        .await;

    assert_eq!(events, [SenderEvent::Accepted, SenderEvent::Done]);
    let folder = bench.downloads.path().join("Downloads");
    assert!(std::fs::read(folder.join("lines.txt")).unwrap() == text);
    assert!(
        bench.carried < text.len() / 5,
        "{} bytes on the channel for a file of {}",
        bench.carried,
        text.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declined_transfer_writes_nothing_and_leaves_the_screen() {
    let mut bench = bench(true);
    let (_source, plan, _big) = two_files();
    let mut sender = Sender::new(plan);
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;

    bench.answer(false);
    let events = bench
        .carry(&mut sender, |_, events| !events.is_empty())
        .await;
    assert_eq!(events, [SenderEvent::Declined]);
    assert_eq!(bench.stage(), None);
    assert!(bench.saved().is_empty());
    assert!(bench.slot_is_free());
}

/// Stop for this device, or its cast ending, in the middle of a file: the
/// half file is removed, the channel is closed, and the screen says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_mid_file_removes_the_half_file_and_closes_the_channel() {
    let mut bench = bench(true);
    let (_source, plan, _big) = two_files();
    let mut sender = Sender::new(plan);
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;
    bench.answer(true);
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Receiving { written, .. }) if written > 0)
        })
        .await;
    assert_eq!(bench.saved().len(), 1, "one half file while receiving");

    // What `stop_files` does: the command queue is dropped.
    bench.commands = None;
    (&mut bench.task).await.unwrap();
    assert!(bench.closed.load(Ordering::SeqCst));
    assert!(bench.saved().is_empty(), "{:?}", bench.saved());
    assert!(bench.slot_is_free());
    assert!(matches!(bench.stage(), Some(TransferStage::Ended { .. })));
}

/// The accept rule already closes a `files` channel with no grant. If frames
/// arrive anyway, the transfer rules refuse the offer themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offer_without_the_permission_is_refused_and_never_shown() {
    let mut bench = bench(false);
    let (_source, plan, _big) = two_files();
    let mut sender = Sender::new(plan);
    let events = bench
        .carry(&mut sender, |_, events| !events.is_empty())
        .await;
    assert!(matches!(events[0], SenderEvent::Failed(_)));
    assert!(bench.saved().is_empty());
    assert!(!matches!(
        bench.stage(),
        Some(TransferStage::Offered { .. })
    ));
}

/// A peer that does not speak the protocol gets the channel closed, with
/// nothing shown and nothing written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn garbage_on_the_files_channel_closes_it() {
    let mut bench = bench(true);
    bench
        .to_receiver
        .as_ref()
        .unwrap()
        .send(b"\x09not a frame".to_vec())
        .unwrap();
    (&mut bench.task).await.unwrap();
    assert!(bench.closed.load(Ordering::SeqCst));
    assert_eq!(bench.stage(), None);
    assert!(bench.saved().is_empty());
}

/// Saving a file must not make the session loop wait. The transfer task
/// holds the transfer rules while it writes; the session loop uses only the
/// grants, and can take them the whole time.
#[test]
fn the_grants_stay_reachable_while_the_transfer_rules_are_held() {
    let id = ConnectionId::for_test(1).to_string();
    let mut abilities = Abilities::new(security().paired);
    let prompt = abilities
        .request(&id, "Guest", Ability::Files, Scope::Session)
        .unwrap()
        .id();
    abilities.decide(prompt, true);
    let rules = Arc::new(Rules {
        abilities: Mutex::new(abilities),
        transfers: Mutex::new(QuickSend::new(Limits::default())),
    });

    // Stands in for a transfer task in the middle of a slow disk write.
    let held = rules.transfers.lock().unwrap();
    let (done, answer) = std::sync::mpsc::channel();
    let session_loop = Arc::clone(&rules);
    std::thread::spawn(move || {
        let mut abilities = session_loop.abilities.lock().unwrap();
        abilities.end_session(&id);
        let _ = done.send(abilities.is_granted(&id, Ability::Files));
    });
    let still_granted = answer
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("the grants were blocked by a file being saved");
    drop(held);
    assert!(!still_granted);
}

/// Accept counts only if the permission still stands at that moment: one
/// that was stopped while the offer was on screen accepts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accept_after_the_permission_was_stopped_writes_nothing() {
    let mut bench = bench(true);
    let (_source, plan, _big) = two_files();
    let mut sender = Sender::new(plan);
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;

    bench
        .rules
        .abilities
        .lock()
        .unwrap()
        .end_session(&ConnectionId::for_test(1).to_string());
    bench.answer(true);
    let events = bench
        .carry(&mut sender, |_, events| !events.is_empty())
        .await;
    assert_eq!(events, [SenderEvent::Declined]);
    assert!(bench.saved().is_empty());
    assert!(bench.slot_is_free());
}

/// The sender gave up (Cancel there) while its question was still on screen
/// here: the question goes, nothing is granted, and another device can ask.
#[test]
fn a_withdrawn_files_request_takes_its_question_off_the_screen() {
    let mut session = loop_under_test();
    let mut first = join(&mut session, 1);
    let mut second = join(&mut session, 2);
    drain(&mut first);
    drain(&mut second);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let flag = files_flag(&mut session);

    send_as_owner(&mut session, files_request());
    assert!(files_view(&session).ask.is_some());
    let prompt = files_prompt(&session);
    send_as_owner(&mut session, ability("files", AbilityAction::Stop));
    assert_eq!(files_view(&session).ask, None);
    assert!(first.try_recv().is_err(), "a withdrawal needs no answer");

    // An Allow that was already on its way grants nothing.
    session.handle_files_decision(ConnectionId::for_test(1), prompt, true);
    assert!(first.try_recv().is_err());
    assert!(!flag.load(Ordering::SeqCst));

    // The question slot is free for the other device.
    let second_reply = session.active[1].reply.clone();
    session.handle_message(
        incoming(files_request(), &second_reply, ConnectionId::for_test(2)),
        &webrtc_tx,
    );
    assert!(second.try_recv().is_err());
    assert_eq!(
        files_view(&session).ask.map(|a| a.connection),
        Some(ConnectionId::for_test(2))
    );
}

/// After the transfer is over, a frame from the sender that crossed with our
/// last answer is dropped. The receiver does not close the channel for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_after_the_transfer_is_over_does_not_make_the_receiver_close() {
    let mut bench = bench(true);
    let (_source, plan, _big) = two_files();
    let mut sender = Sender::new(plan);
    bench
        .carry(&mut sender, |b, _| {
            matches!(b.stage(), Some(TransferStage::Offered { .. }))
        })
        .await;
    bench.answer(false);
    bench
        .carry(&mut sender, |_, events| !events.is_empty())
        .await;

    // The sender's Cancel, sent before it read the Decline.
    let wire = bench.to_receiver.as_ref().unwrap();
    wire.send(vec![
        0x01, b'{', b'"', b't', b'"', b':', b'"', b'c', b'a', b'n', b'c', b'e', b'l', b'"', b'}',
    ])
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!bench.closed.load(Ordering::SeqCst));
    assert!(!bench.task.is_finished());

    // The sender closes, as it does after a Decline: the task ends.
    bench.to_receiver = None;
    (&mut bench.task).await.unwrap();
    assert!(!bench.closed.load(Ordering::SeqCst));
}

// ── Reach: the consent review of 22 Dec 2026 ─────────────────────────────────

/// A message from a connection which came through the relay.
fn relayed(
    message: SignalingMessage,
    reply: &ConnectionHandle,
    connection: ConnectionId,
) -> IncomingMessage {
    // An ordinary address: only the flag says where it came from.
    IncomingMessage {
        via_feed: true,
        ..incoming(message, reply, connection)
    }
}

/// A message from a host on this network at `peer`.
fn lan_at(
    message: SignalingMessage,
    reply: &ConnectionHandle,
    connection: ConnectionId,
    peer: &str,
) -> IncomingMessage {
    IncomingMessage {
        peer: peer.parse().unwrap(),
        ..incoming(message, reply, connection)
    }
}

fn reach_on(session: &SessionLoop) {
    session.reach.set_on(true, None);
}

fn paired_request() -> SignalingMessage {
    let mut message = request("Alice");
    if let SignalingMessage::SessionRequest { paired, .. } = &mut message {
        *paired = true;
    }
    message
}

/// M1. A stolen remembered secret plus a Reach ID must not skip the code.
#[test]
fn a_relayed_sender_always_gets_a_code_and_is_never_remembered() {
    let mut session = loop_under_test();
    reach_on(&session);
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(paired_request(), &reply, id), &webrtc_tx);
    allow(&mut session, true);
    let Ok(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = rx.try_recv() else {
        panic!("a relayed sender must get a code, never the remembered path");
    };
    let code = shown_code(&session);
    let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
    let key = exchange.finish(&receiver_pub_ecdh).unwrap();
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: key.proof(Side::Sender),
    };
    session.handle_message(relayed(answer, &reply, id), &webrtc_tx);
    assert!(!session.active.is_empty(), "the right code lets it in");
    let store = &session.security.paired;
    assert_eq!(store.count(), 1, "nothing new is remembered");
    assert_eq!(store.secret("sender-1").as_deref(), Some("secret"));

    // And a new sender id is not stored either.
    let mut session = loop_under_test();
    reach_on(&session);
    let (_rx, _) = pair_relayed(&mut session);
    assert_eq!(session.security.paired.count(), 0);
}

/// Like `pair`, through the relay, with Remember ticked.
fn pair_relayed(session: &mut SessionLoop) -> (mpsc::Receiver<SignalingMessage>, ()) {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Alice"), &reply, id), &webrtc_tx);
    allow(session, true);
    let Ok(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = rx.try_recv() else {
        panic!("expected a pairing challenge");
    };
    let code = shown_code(session);
    let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
    let key = exchange.finish(&receiver_pub_ecdh).unwrap();
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: key.proof(Side::Sender),
    };
    session.handle_message(relayed(answer, &reply, id), &webrtc_tx);
    assert!(!session.active.is_empty());
    std::mem::forget(reply);
    (rx, ())
}

/// M2. Any host on the LAN can take an address in 100::/64.
#[test]
fn a_lan_host_in_the_relay_address_block_is_not_treated_as_relayed() {
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    let message = lan_at(request("Alice"), &reply, id, "[100::5]:5000");
    session.handle_message(message, &webrtc_tx);
    assert!(matches!(
        status_of(&session),
        Status::PendingConsent {
            via_relay: false,
            ..
        }
    ));
}

/// M3. With Reach off, a pipe handed over a moment earlier raises no prompt.
#[test]
fn a_relayed_request_while_reach_is_off_is_refused() {
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Alice"), &reply, id), &webrtc_tx);
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(is_reject(&mut rx, RejectReason::Busy));
    assert!(reply.close_requested());
}

/// M3. Withdrawing a request ends the connection, as a refusal does.
#[test]
fn a_withdrawn_request_closes_its_connection() {
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
    let end = SignalingMessage::SessionEnd {
        reason: SessionEndReason::UserStopped,
    };
    session.handle_message(incoming(end, &reply, id), &webrtc_tx);
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(reply.close_requested());
}

/// M3. Else request, withdraw, request again: a new prompt each time, with any name.
#[test]
fn one_connection_raises_at_most_one_prompt() {
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
    let end = SignalingMessage::SessionEnd {
        reason: SessionEndReason::UserStopped,
    };
    session.handle_message(incoming(end, &reply, id), &webrtc_tx);
    session.handle_message(incoming(request("Mallory"), &reply, id), &webrtc_tx);
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(is_reject(&mut rx, RejectReason::Busy));
}

/// M3. A prompt from the relay must not outlive Reach. One from this network stays.
#[test]
fn turning_reach_off_takes_away_a_relayed_prompt_and_leaves_a_lan_one() {
    let mut session = loop_under_test();
    reach_on(&session);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Far"), &reply, id), &webrtc_tx);
    session.reach_turned_off();
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(is_reject(&mut rx, RejectReason::Denied));
    assert!(reply.close_requested());

    let id = ConnectionId::for_test(2);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Near"), &reply, id), &webrtc_tx);
    session.reach_turned_off();
    assert!(matches!(status_of(&session), Status::PendingConsent { .. }));
}

/// L1. The code page says it too.
#[test]
fn the_code_of_a_relayed_sender_is_marked_as_such() {
    let mut session = loop_under_test();
    reach_on(&session);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Far"), &reply, id), &webrtc_tx);
    allow(&mut session, false);
    assert!(matches!(
        status_of(&session),
        Status::ShowingCode {
            via_relay: true,
            ..
        }
    ));
}

/// Race B. The answer can be handled before `Command::ReachOff`, but after the flag.
#[test]
fn a_relayed_code_answer_after_reach_was_turned_off_is_refused() {
    let mut session = loop_under_test();
    reach_on(&session);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Far"), &reply, id), &webrtc_tx);
    allow(&mut session, false);
    let Ok(SignalingMessage::PairingChallenge { receiver_pub_ecdh }) = rx.try_recv() else {
        panic!("expected a pairing challenge");
    };
    let code = shown_code(&session);
    session.reach.set_on(false, None);

    let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
    let key = exchange.finish(&receiver_pub_ecdh).unwrap();
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: key.proof(Side::Sender),
    };
    session.handle_message(relayed(answer, &reply, id), &webrtc_tx);
    assert!(session.active.is_empty(), "let in after Reach was off");
    assert!(is_reject(&mut rx, RejectReason::Denied));
    assert!(reply.close_requested());
    assert_eq!(status_of(&session), Status::Waiting);
}

/// Race B, at Allow.
#[test]
fn allow_for_a_relayed_request_after_reach_was_turned_off_refuses_it() {
    let mut session = loop_under_test();
    reach_on(&session);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(CONNECTION);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(relayed(request("Far"), &reply, id), &webrtc_tx);
    session.reach.set_on(false, None);
    allow(&mut session, false);
    assert!(is_reject(&mut rx, RejectReason::Denied));
    assert!(reply.close_requested());
    assert_eq!(status_of(&session), Status::Waiting);
}

// ── Shared Clipboard (#97) ──

use super::clipboard::{ClipboardCommand, ClipboardTask};
use openplay_abilities::clipboard::{Arrived, ClipboardItem, ClipboardLink, ClipboardMode};
use openplay_abilities::input::Millis;

fn clipboard_view(session: &SessionLoop) -> ClipboardView {
    session.clipboard.view.lock().unwrap().clone()
}

/// Presses Allow or Deny on the clipboard question that is on screen.
fn decide_clipboard(session: &mut SessionLoop, connection: ConnectionId, allow: bool) {
    let prompt = clipboard_view(session)
        .ask
        .expect("a clipboard question")
        .prompt;
    session.handle_clipboard_decision(connection, prompt, allow);
}

fn clipboard_request() -> SignalingMessage {
    ability("clipboard", AbilityAction::Request)
}

fn clipboard_answer(action: AbilityAction) -> Option<SignalingMessage> {
    Some(ability("clipboard", action))
}

/// Asking is not being allowed: a person presses Allow, for this cast only.
#[test]
fn a_clipboard_request_waits_for_a_person_and_allow_grants_it() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = session.clipboard_allowed_flag(id);

    send_as_owner(&mut session, clipboard_request());
    assert!(rx.try_recv().is_err(), "no answer before a person decides");
    assert!(!flag.load(Ordering::SeqCst));
    let ask = clipboard_view(&session).ask.expect("a clipboard question");
    assert_eq!((ask.connection, ask.sender_name.as_str()), (id, "Guest"));
    // It is its own question: the files one is not raised by it.
    assert_eq!(files_view(&session).ask, None);

    decide_clipboard(&mut session, id, true);
    assert_eq!(rx.try_recv().ok(), clipboard_answer(AbilityAction::Grant));
    assert!(flag.load(Ordering::SeqCst));
    assert_eq!(clipboard_view(&session).ask, None);
    // A yes to the clipboard is not a yes to files.
    assert!(!files_flag(&mut session).load(Ordering::SeqCst));

    // Asking again after a yes is answered yes, with no new question.
    send_as_owner(&mut session, clipboard_request());
    assert_eq!(rx.try_recv().ok(), clipboard_answer(AbilityAction::Grant));
    assert_eq!(clipboard_view(&session).ask, None);
}

/// An Allow meant for a question that has gone must not answer the next one.
#[test]
fn an_answer_to_an_earlier_clipboard_question_is_dropped() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = session.clipboard_allowed_flag(id);

    send_as_owner(&mut session, clipboard_request());
    let earlier = clipboard_view(&session).ask.expect("a question").prompt;
    send_as_owner(&mut session, ability("clipboard", AbilityAction::Stop));
    send_as_owner(&mut session, clipboard_request());
    let now = clipboard_view(&session).ask.expect("a new question").prompt;
    assert_ne!(earlier, now);
    drain(&mut rx);

    session.handle_clipboard_decision(id, earlier, true);
    assert!(rx.try_recv().is_err(), "nothing is granted");
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(
        clipboard_view(&session).ask.map(|ask| ask.prompt),
        Some(now),
        "the new question still waits"
    );

    session.handle_clipboard_decision(id, now, true);
    assert!(flag.load(Ordering::SeqCst));
}

#[test]
fn a_no_to_the_clipboard_stands_for_the_rest_of_the_cast() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = session.clipboard_allowed_flag(id);
    let denied = || {
        clipboard_answer(AbilityAction::Deny {
            reason: AbilityDenyReason::Denied,
        })
    };

    send_as_owner(&mut session, clipboard_request());
    decide_clipboard(&mut session, id, false);
    assert_eq!(rx.try_recv().ok(), denied());
    for _ in 0..3 {
        send_as_owner(&mut session, clipboard_request());
        assert_eq!(rx.try_recv().ok(), denied());
        assert_eq!(clipboard_view(&session).ask, None);
    }
    assert!(!flag.load(Ordering::SeqCst));
    assert_eq!(session.active.len(), 1, "the cast carries on");
}

/// One question on screen at a time, whatever it is about: while the files
/// question is up, a clipboard request is told "busy", and the other way.
#[test]
fn the_files_and_clipboard_questions_do_not_overlap() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let busy = |kind: &str| {
        Some(ability(
            kind,
            AbilityAction::Deny {
                reason: AbilityDenyReason::Busy,
            },
        ))
    };

    send_as_owner(&mut session, files_request());
    send_as_owner(&mut session, clipboard_request());
    assert_eq!(rx.try_recv().ok(), busy("clipboard"));
    assert!(files_view(&session).ask.is_some());
    assert_eq!(clipboard_view(&session).ask, None);

    answer_files(&mut session, id, false);
    drain(&mut rx);
    send_as_owner(&mut session, clipboard_request());
    assert!(clipboard_view(&session).ask.is_some());
    send_as_owner(&mut session, files_request());
    // Files were denied for this cast, so that answer is "denied", not a
    // question on top of the clipboard one.
    assert!(rx.try_recv().is_ok());
    assert_eq!(files_view(&session).ask, None);
    assert!(clipboard_view(&session).ask.is_some());
}

#[test]
fn the_clipboard_permission_ends_with_stop_and_with_the_session() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let flag = session.clipboard_allowed_flag(id);
    let granted = |session: &SessionLoop| {
        session
            .files
            .rules
            .abilities
            .lock()
            .unwrap()
            .is_granted(&id.to_string(), Ability::Clipboard)
    };
    let allow = |session: &mut SessionLoop, rx: &mut mpsc::Receiver<SignalingMessage>| {
        send_as_owner(session, clipboard_request());
        decide_clipboard(session, id, true);
        drain(rx);
    };

    allow(&mut session, &mut rx);
    assert!(granted(&session) && flag.load(Ordering::SeqCst));

    // Stop on this device: the sender is told, the cast carries on.
    session.stop_clipboard_and_tell(id);
    assert_eq!(rx.try_recv().ok(), clipboard_answer(AbilityAction::Stop));
    assert!(!granted(&session) && !flag.load(Ordering::SeqCst));
    assert_eq!(session.active.len(), 1);

    // The sender says stop.
    allow(&mut session, &mut rx);
    send_as_owner(&mut session, ability("clipboard", AbilityAction::Stop));
    assert!(!granted(&session) && !flag.load(Ordering::SeqCst));

    // The session ends. A files grant of the same device goes with it too.
    allow(&mut session, &mut rx);
    session.tear_down(id, SessionEndReason::UserStopped);
    assert!(!granted(&session) && !flag.load(Ordering::SeqCst));
    assert!(session.clipboard.links.is_empty());
}

// The `clipboard` channel, with a real link on the other end of a fake wire.

struct ClipBench {
    view: SharedClipboardView,
    rules: Arc<Rules>,
    /// The other device's end.
    peer: ClipboardLink,
    to_receiver: Option<mpsc::UnboundedSender<Vec<u8>>>,
    from_receiver: mpsc::UnboundedReceiver<Vec<u8>>,
    commands: Option<mpsc::UnboundedSender<ClipboardCommand>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    /// The accept rule's flag, and "do not ask about this device again".
    allowed: Arc<std::sync::atomic::AtomicBool>,
    denied: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

fn clip_bench() -> ClipBench {
    let id = ConnectionId::for_test(1);
    let mut abilities = Abilities::new(security().paired);
    let prompt = abilities
        .request(&id.to_string(), "Guest", Ability::Clipboard, Scope::Session)
        .unwrap()
        .id();
    abilities.decide(prompt, true);
    let rules = Arc::new(Rules {
        abilities: Mutex::new(abilities),
        transfers: Mutex::new(QuickSend::new(Limits::default())),
    });
    let view = SharedClipboardView::default();
    let (to_receiver, frames) = mpsc::unbounded_channel();
    let (wire, from_receiver) = mpsc::unbounded_channel();
    let (commands, commands_rx) = mpsc::unbounded_channel();
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let allowed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let denied = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let job = ClipboardTask {
        connection: id,
        sender_name: "Guest".to_string(),
        rules: Arc::clone(&rules),
        view: Arc::clone(&view),
        started: std::time::Instant::now(),
        allowed: Arc::clone(&allowed),
        denied: Arc::clone(&denied),
        tell: None,
    };
    let on_close = Arc::clone(&closed);
    let task = tokio::spawn(job.run(Wire(wire), frames, commands_rx, move || {
        on_close.store(true, Ordering::SeqCst);
    }));
    ClipBench {
        view,
        rules,
        peer: ClipboardLink::new(&id.to_string(), ClipboardMode::OnDemand),
        to_receiver: Some(to_receiver),
        from_receiver,
        commands: Some(commands),
        closed,
        allowed,
        denied,
        task,
    }
}

impl ClipBench {
    fn granted(&self) -> bool {
        self.rules
            .abilities
            .lock()
            .unwrap()
            .is_granted(&ConnectionId::for_test(1).to_string(), Ability::Clipboard)
    }

    /// One whole item as the other device would send it, from a fresh link
    /// so that device's own sending limit does not get in the way.
    fn item_frames(&self, text: &str) -> Vec<Vec<u8>> {
        let grants = self.peer_grants_always();
        ClipboardLink::new(
            &ConnectionId::for_test(1).to_string(),
            ClipboardMode::OnDemand,
        )
        .send_now(&grants, &ClipboardItem::text(text), Millis(0))
        .unwrap()
    }

    /// Grants the other device holds on its own side, whatever happens here.
    fn peer_grants_always(&self) -> Abilities {
        let mut abilities = Abilities::new(security().paired);
        let key = ConnectionId::for_test(1).to_string();
        let prompt = abilities
            .request(&key, "Guest", Ability::Clipboard, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(prompt, true);
        abilities
    }

    /// The grants the other device's own link checks: it allowed sharing too.
    fn peer_grants(&self) -> Abilities {
        self.rules.abilities.lock().unwrap().clone()
    }

    /// Waits for the task to end, and fails if it does not.
    async fn ended(&mut self) {
        tokio::time::timeout(std::time::Duration::from_secs(10), &mut self.task)
            .await
            .expect("the channel was not closed")
            .unwrap();
    }

    async fn until<T>(&mut self, mut ready: impl FnMut(&mut ClipBench) -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(value) = ready(self) {
                return value;
            }
            assert!(std::time::Instant::now() < deadline, "timed out");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_crosses_the_clipboard_channel_both_ways() {
    let mut bench = clip_bench();
    let grants = bench.peer_grants();

    // From the other device to this one: it is handed to the window.
    let big = "é".repeat(20_000);
    for text in ["hello from the laptop", big.as_str()] {
        let frames = bench
            .peer
            .send_now(&grants, &ClipboardItem::text(text), Millis(0))
            .unwrap();
        for frame in frames {
            bench.to_receiver.as_ref().unwrap().send(frame).unwrap();
        }
        let arrived = bench.until(|b| b.view.lock().unwrap().arrived.take()).await;
        assert_eq!(arrived.text, text);
        assert_eq!(arrived.sender_name, "Guest");
    }

    // From this one to the other device: only on "Send clipboard".
    assert!(
        bench.from_receiver.try_recv().is_err(),
        "nothing leaves unasked"
    );
    let command = ClipboardCommand::Send("copied on the board".to_string());
    bench.commands.as_ref().unwrap().send(command).ok().unwrap();
    let got = bench
        .until(|b| {
            let frame = b.from_receiver.try_recv().ok()?;
            match b.peer.on_frame(&grants, &frame, Millis(1)) {
                Arrived::Text(text) => Some(text),
                Arrived::Nothing => None,
                other => panic!("the other device got {other:?}"),
            }
        })
        .await;
    assert_eq!(got, "copied on the board");
    let note = bench.until(|b| b.view.lock().unwrap().note.take()).await;
    assert_eq!(note, "Sending the clipboard to Guest.");
    assert!(!bench.closed.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_that_may_not_be_sent_is_not_sent_and_the_person_is_told_why() {
    let mut bench = clip_bench();
    let send = |b: &ClipBench, text: String| {
        let _ = b
            .commands
            .as_ref()
            .unwrap()
            .send(ClipboardCommand::Send(text));
    };

    send(&bench, String::new());
    let note = bench.until(|b| b.view.lock().unwrap().note.take()).await;
    assert_eq!(note, "The clipboard has no text to send.");

    send(&bench, "x".repeat(64 * 1024 + 1));
    let note = bench.until(|b| b.view.lock().unwrap().note.take()).await;
    assert!(note.contains("too long"), "{note}");
    assert!(bench.from_receiver.try_recv().is_err(), "nothing was sent");

    // The permission is stopped while the channel is still open: text from
    // here is not sent, and text that arrives is dropped.
    bench
        .rules
        .abilities
        .lock()
        .unwrap()
        .stop(&ConnectionId::for_test(1).to_string(), Ability::Clipboard);
    send(&bench, "late".to_string());
    let note = bench.until(|b| b.view.lock().unwrap().note.take()).await;
    assert_eq!(note, "Clipboards are no longer shared with that device.");
    for frame in bench.item_frames("also late") {
        bench.to_receiver.as_ref().unwrap().send(frame).unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(bench.view.lock().unwrap().arrived.is_none());
    assert!(bench.from_receiver.try_recv().is_err());
}

/// Sharing is an open channel. However the channel ends, the permission
/// ends with it, so the device cannot open another one that no line on
/// screen shows. After breaking the rules it is not asked about again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_permission_ends_with_the_channel_and_a_rule_breaker_is_not_asked_again() {
    // Garbage on the channel.
    let mut bench = clip_bench();
    bench
        .to_receiver
        .as_ref()
        .unwrap()
        .send(vec![0x09, 1, 2, 3])
        .unwrap();
    (&mut bench.task).await.unwrap();
    assert!(bench.closed.load(Ordering::SeqCst), "the channel is closed");
    assert!(bench.view.lock().unwrap().arrived.is_none());
    assert!(!bench.granted(), "the permission is gone");
    assert!(
        !bench.allowed.load(Ordering::SeqCst),
        "a new channel is refused"
    );
    assert!(
        bench.denied.load(Ordering::SeqCst),
        "and it is not asked again"
    );
    assert!(bench.view.lock().unwrap().shared.is_empty());

    // The other device closes the channel in the ordinary way: the
    // permission ends too, and it may ask again.
    let mut bench = clip_bench();
    bench.to_receiver = None;
    (&mut bench.task).await.unwrap();
    assert!(
        !bench.closed.load(Ordering::SeqCst),
        "nothing left to close"
    );
    assert!(!bench.granted());
    assert!(!bench.allowed.load(Ordering::SeqCst));
    assert!(!bench.denied.load(Ordering::SeqCst));

    // Stop on this device: the session loop took the permission away and
    // dropped the command queue; the task only closes the channel.
    let mut bench = clip_bench();
    bench.commands = None;
    (&mut bench.task).await.unwrap();
    assert!(bench.closed.load(Ordering::SeqCst));
    assert!(!bench.denied.load(Ordering::SeqCst));
}

/// A device that keeps sending what no honest device sends does not get to
/// keep the channel: after three such items in a row it is closed, and the
/// device is not asked about again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn items_refused_in_a_row_close_the_channel() {
    let not_utf8 = |wire: &mpsc::UnboundedSender<Vec<u8>>| {
        let mut start = vec![0x01];
        start.extend_from_slice(br#"{"t":"text","v":1,"bytes":2}"#);
        wire.send(start).unwrap();
        wire.send(vec![0x02, 0xff, 0xfe]).unwrap();
    };
    let mut bench = clip_bench();
    let wire = bench.to_receiver.clone().unwrap();
    for _ in 0..3 {
        not_utf8(&wire);
    }
    bench.ended().await;
    assert!(bench.closed.load(Ordering::SeqCst));
    assert!(!bench.granted());
    assert!(bench.denied.load(Ordering::SeqCst));

    // Too many good items in a short time is something an honest device can
    // run into, when a stalled network delivers its items together. A few
    // such refusals close nothing; a long run of them closes the channel,
    // and the device may ask again.
    let mut bench = clip_bench();
    let wire = bench.to_receiver.clone().unwrap();
    for n in 0..8 {
        for frame in bench.item_frames(&format!("item {n}")) {
            wire.send(frame).unwrap();
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !bench.task.is_finished(),
        "three rate-limit refusals close nothing"
    );
    assert!(bench.granted() && !bench.denied.load(Ordering::SeqCst));
    for n in 8..30 {
        for frame in bench.item_frames(&format!("item {n}")) {
            // The task may close the channel before the last of these is sent:
            // that is what is being tested, so a failed send is fine here.
            let _ = wire.send(frame);
        }
    }
    bench.ended().await;
    assert!(bench.closed.load(Ordering::SeqCst));
    assert!(!bench.granted(), "the permission ended with the channel");
    assert!(!bench.denied.load(Ordering::SeqCst), "but it may ask again");

    // Refusals that are not in a row do not add up: a good item between
    // them starts the count again. (Two bad, one good, two bad.)
    let mut bench = clip_bench();
    let wire = bench.to_receiver.clone().unwrap();
    let bad = |wire: &mpsc::UnboundedSender<Vec<u8>>| {
        // A whole item of two bytes that are not UTF-8: refused.
        let mut start = vec![0x01];
        start.extend_from_slice(br#"{"t":"text","v":1,"bytes":2}"#);
        wire.send(start).unwrap();
        wire.send(vec![0x02, 0xff, 0xfe]).unwrap();
    };
    bad(&wire);
    bad(&wire);
    for frame in bench.item_frames("fine") {
        wire.send(frame).unwrap();
    }
    bad(&wire);
    bad(&wire);
    let arrived = bench.until(|b| b.view.lock().unwrap().arrived.take()).await;
    assert_eq!(arrived.text, "fine");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !bench.task.is_finished(),
        "four refusals, never three in a row"
    );
    assert!(!bench.closed.load(Ordering::SeqCst));
}

/// Clipboard text must never reach a log through a `Debug` print.
#[test]
fn clipboard_text_does_not_show_in_debug_output() {
    let view = ClipboardView {
        arrived: Some(ArrivedText {
            at: std::time::Instant::now(),
            connection: ConnectionId::for_test(1),
            sender_name: "Guest".to_string(),
            text: "top secret".to_string(),
        }),
        ..ClipboardView::default()
    };
    let command = Command::ClipboardSend(
        ConnectionId::for_test(1),
        ClipboardText("top secret".to_string()),
    );
    let shown = format!("{view:?} {command:?}");
    assert!(!shown.contains("secret"), "{shown}");
}

/// Stopping files must not touch the clipboard, and the other way round:
/// each Stop ends its own permission and its own question only.
#[test]
fn stopping_files_leaves_the_clipboard_shared_and_the_other_way_round() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    let key = id.to_string();
    let clipboard_flag = session.clipboard_allowed_flag(id);
    let files_flag = files_flag(&mut session);
    let granted = |session: &SessionLoop, ability: Ability| {
        session
            .files
            .rules
            .abilities
            .lock()
            .unwrap()
            .is_granted(&key, ability)
    };

    send_as_owner(&mut session, clipboard_request());
    decide_clipboard(&mut session, id, true);
    send_as_owner(&mut session, files_request());
    answer_files(&mut session, id, true);
    drain(&mut rx);
    assert!(granted(&session, Ability::Clipboard) && granted(&session, Ability::Files));

    // The sender stops files (as it does on Cancel).
    send_as_owner(&mut session, ability("files", AbilityAction::Stop));
    assert!(!granted(&session, Ability::Files) && !files_flag.load(Ordering::SeqCst));
    assert!(
        granted(&session, Ability::Clipboard),
        "the clipboard is still shared"
    );
    assert!(clipboard_flag.load(Ordering::SeqCst));

    // And the other way round.
    send_as_owner(&mut session, files_request());
    answer_files(&mut session, id, true);
    drain(&mut rx);
    send_as_owner(&mut session, ability("clipboard", AbilityAction::Stop));
    assert!(!granted(&session, Ability::Clipboard) && !clipboard_flag.load(Ordering::SeqCst));
    assert!(granted(&session, Ability::Files) && files_flag.load(Ordering::SeqCst));

    // A files Stop does not take a clipboard question off the screen.
    send_as_owner(&mut session, clipboard_request());
    assert!(clipboard_view(&session).ask.is_some());
    send_as_owner(&mut session, ability("files", AbilityAction::Stop));
    assert!(clipboard_view(&session).ask.is_some());
    decide_clipboard(&mut session, id, true);
    assert_eq!(rx.try_recv().ok(), clipboard_answer(AbilityAction::Grant));
}

/// After Allow, and before the sender opens its channel, the person already
/// sees the permission and can stop it.
#[test]
fn an_allowed_but_unconnected_device_can_be_seen_and_stopped() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    send_as_owner(&mut session, clipboard_request());
    assert!(
        clipboard_view(&session).shared.is_empty(),
        "not before Allow"
    );
    decide_clipboard(&mut session, id, true);
    let shared = clipboard_view(&session).shared;
    assert_eq!(shared.len(), 1);
    assert_eq!((shared[0].connection, shared[0].connected), (id, false));

    session.stop_clipboard_and_tell(id);
    assert!(clipboard_view(&session).shared.is_empty());
}

/// Text that arrived and was not yet put on the clipboard is dropped when
/// sharing with that device stops.
#[test]
fn text_that_waits_is_dropped_when_sharing_stops() {
    let mut session = loop_under_test();
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    let id = ConnectionId::for_test(1);
    send_as_owner(&mut session, clipboard_request());
    decide_clipboard(&mut session, id, true);
    session.clipboard.view.lock().unwrap().arrived = Some(ArrivedText {
        at: std::time::Instant::now(),
        connection: ConnectionId::for_test(1),
        sender_name: "Guest".to_string(),
        text: "waiting".to_string(),
    });
    session.stop_clipboard_and_tell(id);
    assert!(session.clipboard.view.lock().unwrap().arrived.is_none());

    // Text that waits from another device is not touched: not by stopping
    // this device, and not by the end of a session that never shared.
    let mut other = join(&mut session, 2);
    drain(&mut other);
    let waiting = ArrivedText {
        at: std::time::Instant::now(),
        connection: ConnectionId::for_test(2),
        sender_name: "Other".to_string(),
        text: "from the other device".to_string(),
    };
    session.clipboard.view.lock().unwrap().arrived = Some(waiting.clone());
    session.stop_clipboard(id);
    session.tear_down(id, SessionEndReason::UserStopped);
    assert!(session.clipboard.view.lock().unwrap().arrived == Some(waiting));
    session.stop_clipboard(ConnectionId::for_test(2));
    assert!(session.clipboard.view.lock().unwrap().arrived.is_none());
}

/// An item that began while clipboards were shared and ends after sharing
/// was stopped is not put on the clipboard. The session loop's Stop takes
/// both the grant and the accept flag; each is checked on its own here, so
/// that the check of the grant (`still_shared`) is covered too: the flag is
/// also read again when the text is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_that_finishes_after_sharing_stopped_is_dropped() {
    for grant_only in [true, false] {
        let bench = clip_bench();
        let wire = bench.to_receiver.clone().unwrap();
        // Three frames: the start and two of data.
        let frames = bench.item_frames(&"x".repeat(20_000));
        assert_eq!(frames.len(), 3);
        wire.send(frames[0].clone()).unwrap();
        wire.send(frames[1].clone()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        bench
            .rules
            .abilities
            .lock()
            .unwrap()
            .stop(&ConnectionId::for_test(1).to_string(), Ability::Clipboard);
        if !grant_only {
            bench.allowed.store(false, Ordering::SeqCst);
        }

        wire.send(frames[2].clone()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            bench.view.lock().unwrap().arrived.is_none(),
            "text reached the window after sharing was stopped (grant only: {grant_only})"
        );
    }
}

/// Stop lands between the task's last look at the permission and the moment
/// it hands the text over. The text must not be left for the window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_text_is_handed_over_drops_it() {
    let bench = clip_bench();
    {
        // Holding the view stops the task at the last step. Blocking sleeps:
        // the task runs on another thread.
        let _view = bench.view.lock().unwrap();
        for frame in bench.item_frames("just too late") {
            bench.to_receiver.as_ref().unwrap().send(frame).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        bench.allowed.store(false, Ordering::SeqCst);
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(bench.view.lock().unwrap().arrived.is_none());
}

/// On a shared board the text would stay for the next guest: the clipboard is
/// not offered in room mode, and no question comes up.
#[test]
fn room_mode_does_not_share_clipboards() {
    let mut session = loop_under_test();
    session.config.room_mode = true;
    let mut rx = join(&mut session, 1);
    drain(&mut rx);
    send_as_owner(&mut session, clipboard_request());
    assert_eq!(
        rx.try_recv().ok(),
        clipboard_answer(AbilityAction::Deny {
            reason: AbilityDenyReason::Unsupported,
        })
    );
    assert_eq!(clipboard_view(&session).ask, None);
    // Only the clipboard: files are still asked about.
    send_as_owner(&mut session, files_request());
    assert!(files_view(&session).ask.is_some());
}

/// Asking and stopping in turns must not bring the question back for ever.
#[test]
fn a_device_that_keeps_taking_its_question_back_is_denied() {
    for kind in ["clipboard", "files"] {
        let mut session = loop_under_test();
        let mut rx = join(&mut session, 1);
        drain(&mut rx);
        let asked = |session: &SessionLoop| {
            files_view(session).ask.is_some() || clipboard_view(session).ask.is_some()
        };
        for _ in 0..3 {
            send_as_owner(&mut session, ability(kind, AbilityAction::Request));
            assert!(asked(&session), "{kind}");
            send_as_owner(&mut session, ability(kind, AbilityAction::Stop));
            // A Stop with no question open does not count.
            send_as_owner(&mut session, ability(kind, AbilityAction::Stop));
            assert!(!asked(&session), "{kind}");
        }
        assert!(rx.try_recv().is_err(), "{kind}");
        send_as_owner(&mut session, ability(kind, AbilityAction::Request));
        assert!(!asked(&session), "{kind}");
        assert_eq!(
            rx.try_recv().ok(),
            Some(ability(
                kind,
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Denied
                }
            ))
        );
    }
}

/// `fixtures/discovery/txt_record.json`: the mDNS record this receiver
/// advertises (`txt_record`, `TxtRecord::to_properties`, in order), which the
/// Android receiver must advertise too (`android/core-net`'s
/// `ReceiverTxtFixturesTest`). A Linux sender finds a phone only if the two
/// agree. `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures`
/// writes the file; without it the test compares.
#[test]
fn txt_record_fixtures() {
    let fingerprint = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:\
                       AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";
    let cases: Vec<serde_json::Value> = [
        ("Living Room", 7290_u16, 30_u32),
        ("Pixel 9 (OpenPlay)", 41234, 60),
        ("Café board", 1, 15),
    ]
    .into_iter()
    .map(|(name, port, framerate)| {
        let config = AppConfig {
            display_name: name.to_string(),
            port,
            framerate,
            ..AppConfig::default()
        };
        let properties: Vec<[String; 2]> = txt_record(&config, fingerprint)
            .to_properties()
            .into_iter()
            .map(|(k, v)| [k, v])
            .collect();
        serde_json::json!({
            "display_name": name,
            "fingerprint": fingerprint,
            "port": port,
            "framerate": framerate,
            "properties": properties,
        })
    })
    .collect();
    let fresh = serde_json::json!({
        "service_type": openplay_discovery::SERVICE_TYPE,
        "default_port": openplay_discovery::DEFAULT_PORT,
        "cases": cases,
    });

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/discovery/txt_record.json");
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .expect("fixtures/discovery/txt_record.json missing or unreadable; write it with OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures");
    assert_eq!(
        saved, fresh,
        "the TXT record changed: OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures, then change android/core-net's ReceiverTxt to match"
    );
}

// ── Reach: the gate's rules for a relayed sender, for the Android port ───────

/// One scripted connection: its handle, what was sent to it, and the last
/// challenge (pairing message or nonce) it got.
type ScriptedConnection = (
    ConnectionHandle,
    mpsc::Receiver<SignalingMessage>,
    Option<String>,
);

/// Runs one scripted step of `fixtures/reach/gate.json` on the real session loop.
struct GateScript {
    session: SessionLoop,
    connections: std::collections::BTreeMap<u64, ScriptedConnection>,
}

impl GateScript {
    fn new(remembered: &[&str], reach: bool) -> Self {
        let session = loop_under_test();
        for id in remembered {
            session.security.paired.remember(id, "secret").unwrap();
        }
        session.reach.set_on(reach, None);
        Self {
            session,
            connections: Default::default(),
        }
    }

    fn handle(&mut self, number: u64) -> ConnectionHandle {
        let id = ConnectionId::for_test(number);
        let entry = self.connections.entry(number).or_insert_with(|| {
            let (reply, rx) = ConnectionHandle::for_test(id, 16);
            (reply, rx, None)
        });
        entry.0.clone()
    }

    fn send(&mut self, number: u64, message: SignalingMessage, peer: &str, via_relay: bool) {
        let reply = self.handle(number);
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        self.session.handle_message(
            IncomingMessage {
                message,
                reply,
                connection: ConnectionId::for_test(number),
                peer: format!("{peer}:5000").parse().unwrap(),
                via_feed: via_relay,
            },
            &webrtc_tx,
        );
    }

    /// Runs `step` and returns what it led to.
    fn run(&mut self, step: &serde_json::Value) -> serde_json::Value {
        let number = step["connection"].as_u64().unwrap_or(0);
        let via_relay = step["via_relay"].as_bool().unwrap_or(false);
        let peer = step["peer"].as_str().unwrap_or("192.0.2.1");
        match step["do"].as_str().unwrap() {
            "request" => {
                let message = SignalingMessage::SessionRequest {
                    display_name: step["name"].as_str().unwrap().to_string(),
                    protocol_version: PROTOCOL_VERSION,
                    capabilities: Capabilities::default(),
                    sender_id: step["sender_id"].as_str().unwrap().to_string(),
                    paired: step["paired"].as_bool().unwrap(),
                    files_only: false,
                };
                self.send(number, message, peer, via_relay);
            }
            "decide" => self.session.handle_decision(Decision {
                connection: ConnectionId::for_test(number),
                accept: step["accept"].as_bool().unwrap(),
                remember: step["remember"].as_bool().unwrap(),
            }),
            "code" => {
                let challenge = self.connections[&number].2.clone().unwrap();
                let code = match (step["right"].as_bool().unwrap(), status_of(&self.session)) {
                    (true, Status::ShowingCode { code, .. }) => code,
                    (true, other) => panic!("no code on screen: {other:?}"),
                    (false, _) => "999999".to_string(),
                };
                let (exchange, message) = CodeExchange::start(Side::Sender, &code, FINGERPRINT);
                let key = exchange.finish(&challenge).unwrap();
                let answer = SignalingMessage::PairingResponse {
                    sender_pub_ecdh: message,
                    pin_proof: key.proof(Side::Sender),
                };
                self.send(number, answer, peer, via_relay);
            }
            "auth" => {
                let nonce = self.connections[&number].2.clone().unwrap();
                // The secret the sender kept: the one this receiver saved for it.
                let sender_id = step["sender_id"].as_str().unwrap();
                let secret = self.session.security.paired.secret(sender_id).unwrap();
                let answer = SignalingMessage::AuthResponse {
                    nonce: "mine".to_string(),
                    proof: pairing::auth_proof(&secret, Side::Sender, &nonce, "mine", FINGERPRINT),
                };
                self.send(number, answer, peer, via_relay);
            }
            "reach" => {
                let on = step["on"].as_bool().unwrap();
                self.session.reach.set_on(on, None);
                if !on {
                    self.session.reach_turned_off();
                }
            }
            other => panic!("unknown step {other}"),
        }
        self.observe()
    }

    /// Replies sent since the last look (type and reason, never a key or a code),
    /// connections asked to close, what the screen shows, who is on screen, and
    /// how many devices are remembered.
    fn observe(&mut self) -> serde_json::Value {
        let mut sent = Vec::new();
        let mut closed = Vec::new();
        for (number, (reply, rx, challenge)) in &mut self.connections {
            while let Ok(message) = rx.try_recv() {
                match &message {
                    SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                        *challenge = Some(receiver_pub_ecdh.clone());
                    }
                    SignalingMessage::AuthChallenge { nonce } => *challenge = Some(nonce.clone()),
                    _ => {}
                }
                let wire = serde_json::to_value(&message).unwrap();
                let mut one = serde_json::json!({ "connection": number, "type": wire["type"] });
                if let Some(reason) = wire.get("reason") {
                    one["reason"] = reason.clone();
                }
                sent.push(one);
            }
            if reply.close_requested() {
                closed.push(*number);
            }
        }
        let number_of = |id: &ConnectionId| {
            *self
                .connections
                .keys()
                .find(|n| ConnectionId::for_test(**n) == *id)
                .unwrap()
        };
        let status = match status_of(&self.session) {
            Status::Waiting => serde_json::json!({ "kind": "waiting" }),
            Status::PendingConsent {
                sender_name,
                connection,
                via_relay,
                files_only: _,
            } => serde_json::json!({
                "kind": "pending_consent",
                "sender": sender_name,
                "connection": number_of(&connection),
                "via_relay": via_relay,
            }),
            Status::ShowingCode {
                sender_name,
                connection,
                via_relay,
                ..
            } => serde_json::json!({
                "kind": "showing_code",
                "sender": sender_name,
                "connection": number_of(&connection),
                "via_relay": via_relay,
            }),
            other => panic!("unexpected status {other:?}"),
        };
        let admitted: Vec<u64> = self
            .session
            .active
            .iter()
            .map(|a| number_of(&a.connection))
            .collect();
        serde_json::json!({
            "sent": sent,
            "closed": closed,
            "status": status,
            "admitted": admitted,
            "remembered": self.session.security.paired.count(),
        })
    }
}

/// `fixtures/reach/gate.json`: the gate's rules for a sender that came through a
/// relay, as scripts run on the real session loop. Replayed by android/core-protocol
/// (`ReachGateFixturesTest`).
#[test]
fn reach_gate_fixtures() {
    use serde_json::json;
    let far = |connection: u64, sender_id: &str, paired: bool| {
        json!({ "do": "request", "connection": connection, "via_relay": true,
                "peer": "192.0.2.1", "name": "Far", "sender_id": sender_id, "paired": paired })
    };
    let near = |connection: u64, sender_id: &str, paired: bool| {
        json!({ "do": "request", "connection": connection, "via_relay": false,
                "peer": "192.0.2.9", "name": "Near", "sender_id": sender_id, "paired": paired })
    };
    let decide = |connection: u64, accept: bool, remember: bool| json!({ "do": "decide", "connection": connection, "accept": accept, "remember": remember });
    let code = |connection: u64, right: bool, via_relay: bool| json!({ "do": "code", "connection": connection, "right": right, "via_relay": via_relay });
    let reach = |on: bool| json!({ "do": "reach", "on": on });
    // Name, why, remembered sender ids, Reach on at the start, steps.
    type Script = (
        &'static str,
        &'static str,
        Vec<&'static str>,
        bool,
        Vec<serde_json::Value>,
    );
    let scripts: Vec<Script> = vec![
        (
            "a_remembered_sender_over_the_relay_gets_a_code_and_nothing_new_is_remembered",
            "A saved secret plus a Reach ID must not skip the code; Remember is ignored.",
            vec!["sender-1"],
            true,
            vec![far(7, "sender-1", true), decide(7, true, true), code(7, true, true)],
        ),
        (
            "a_new_sender_over_the_relay_is_not_remembered_with_the_box_ticked",
            "The screen's Remember is ignored for a relayed sender.",
            vec![],
            true,
            vec![far(7, "sender-2", false), decide(7, true, true), code(7, true, true)],
        ),
        (
            "the_same_steps_on_this_network_remember_the_sender_and_skip_its_code_next_time",
            "The control: on this network Remember works, and a remembered sender still waits for Allow.",
            vec![],
            true,
            vec![
                near(1, "sender-2", false),
                decide(1, true, true),
                code(1, true, false),
                near(2, "sender-2", true),
                decide(2, true, false),
                json!({ "do": "auth", "connection": 2, "via_relay": false, "sender_id": "sender-2" }),
            ],
        ),
        (
            "a_refused_relayed_sender_starts_no_cooldown",
            "Deny, then another relayed sender from the same address gets a prompt: the wait before the next Reach ID does that job.",
            vec![],
            true,
            vec![far(1, "a", false), decide(1, false, false), far(2, "b", false)],
        ),
        (
            "a_refused_sender_on_this_network_starts_the_cooldown",
            "The control: the same address asking again at once gets busy.",
            vec![],
            true,
            vec![near(1, "a", false), decide(1, false, false), near(2, "b", false)],
        ),
        (
            "a_wrong_code_over_the_relay_ends_the_request_and_starts_no_cooldown",
            "One guess per Allow, and the next relayed sender still gets a prompt.",
            vec![],
            true,
            vec![
                far(1, "a", false),
                decide(1, true, false),
                code(1, false, true),
                far(2, "b", false),
            ],
        ),
        (
            "a_relayed_request_while_reach_is_off_is_refused",
            "A pipe handed over just before Reach was turned off raises no prompt.",
            vec![],
            false,
            vec![far(1, "a", false)],
        ),
        (
            "turning_reach_off_takes_away_a_relayed_prompt_and_leaves_one_from_this_network",
            "Denied and closed; a prompt from this network stays.",
            vec![],
            true,
            vec![far(1, "a", false), reach(false), near(2, "b", false), reach(false)],
        ),
        (
            "turning_reach_off_while_a_relayed_code_is_shown_takes_it_away",
            "The code leaves the screen, and the answer that comes later is ignored.",
            vec![],
            true,
            vec![
                far(1, "a", false),
                decide(1, true, false),
                reach(false),
                code(1, false, true),
            ],
        ),
        (
            "turning_reach_off_leaves_a_relayed_cast_on_screen",
            "Only requests still waiting are refused.",
            vec![],
            true,
            vec![far(1, "a", false), decide(1, true, false), code(1, true, true), reach(false)],
        ),
    ];

    let cases: Vec<serde_json::Value> = scripts
        .into_iter()
        .map(|(name, why, remembered, reach_on, steps)| {
            let mut script = GateScript::new(&remembered, reach_on);
            let steps: Vec<serde_json::Value> = steps
                .into_iter()
                .map(|step| json!({ "step": step.clone(), "after": script.run(&step) }))
                .collect();
            json!({ "name": name, "why": why, "remembered": remembered,
                    "reach_on": reach_on, "steps": steps })
        })
        .collect();
    let fresh = json!({
        "about": "The receiver gate's rules for a sender that came through a Reach relay (`via_relay`), as scripts run on the real `SessionLoop` (net/gate.rs). Each step is `request` (with `via_relay` and the `peer` address), `decide` (Allow or Deny, with the Remember box), `code` (the sender answers with the code on screen when `right`, else with another), `auth` (a remembered sender's answer, with the secret saved for `sender_id`) or `reach` (on or off). `after` holds the replies sent by that step (type and reason only), every connection asked to close so far, the screen, the connections on screen and how many devices are remembered. `remembered` lists the sender ids saved before the script, and `reach_on` whether Reach starts on. The gate's limit is 4 screens (`AppConfig::default`).",
        "max_screens": AppConfig::default().max_screens,
        "cases": cases,
    });

    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/reach/gate.json");
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .expect("fixtures/reach/gate.json missing or unreadable; write it with OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures");
    assert_eq!(
        saved, fresh,
        "the gate's rules for a relayed sender changed: OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures, then change android/core-protocol's Gate to match"
    );
}

/// An Apple device's prompt, code or cast has the screen: an OpenPlay sender
/// gets `Busy` and no prompt (`crate::airplay_rx`).
#[test]
fn an_apple_device_on_screen_makes_a_sender_busy() {
    let mut session = loop_under_test();
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    session.apple.set_casting_for_test(Some("Phone"));

    let id = ConnectionId::for_test(1);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: None,
        })
    ));
    assert!(!session.pending.contains_key(&id));

    // Once it is gone, the same sender is asked about as usual.
    session.apple.set_casting_for_test(None);
    let id = ConnectionId::for_test(2);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(request("Alice"), &reply, id), &webrtc_tx);
    assert!(matches!(status_of(&session), Status::PendingConsent { .. }));
}

/// Consent review 1: a remembered sender after Allow shows nothing (status
/// `Waiting`, no tile) while it proves its secret, but it is on its way in:
/// the Apple side is told it is pending.
#[test]
fn a_remembered_sender_waiting_for_its_proof_counts_as_pending() {
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let (_reply, _rx) = request_from(&mut session, CONNECTION, remembered_request());
    allow(&mut session, false);
    assert_eq!(status_of(&session), Status::Waiting);
    assert!(session.tiles.lock().unwrap().is_empty());
    assert!(session
        .has_pending
        .load(std::sync::atomic::Ordering::SeqCst));
}

mod phone;

// ── Files-only sessions ("Quick Send" without a cast) ──

/// What a sender that wants to send files and show nothing asks with: the
/// flag, and no codec at all.
fn files_only_request(display_name: &str) -> SignalingMessage {
    let mut message = request(display_name);
    if let SignalingMessage::SessionRequest {
        capabilities,
        files_only,
        ..
    } = &mut message
    {
        capabilities.video_codecs.clear();
        capabilities.audio_codecs.clear();
        *files_only = true;
    }
    message
}

/// Lets a files-only sender in through both gates, on connection `number`.
fn join_files_only(session: &mut SessionLoop, number: u64) -> mpsc::Receiver<SignalingMessage> {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(number);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(
        incoming(files_only_request("Guest"), &reply, id),
        &webrtc_tx,
    );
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

const DATA_ONLY_OFFER: &str = "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";

#[test]
fn a_files_only_request_raises_its_own_prompt_and_needs_no_codec() {
    let mut session = loop_under_test();
    let (_reply, mut rx) = request_from(&mut session, 1, files_only_request("Alice"));
    if !openplay_pipeline::data_channels_available() {
        // Files travel on data channels. Without them here, nobody is asked.
        assert!(is_reject(&mut rx, RejectReason::NoCompatibleCodecs));
        assert_eq!(status_of(&session), Status::Waiting);
        return;
    }
    assert!(rx.try_recv().is_err(), "nothing is sent before Allow");
    assert_eq!(
        status_of(&session),
        Status::PendingConsent {
            sender_name: "Alice".to_string(),
            connection: ConnectionId::for_test(1),
            via_relay: false,
            files_only: true,
        }
    );
}

/// The same request without the flag is what a receiver from before this
/// field sees: no H.264, so it is refused and nobody is asked about a screen.
#[test]
fn the_same_request_without_the_flag_is_refused_without_a_prompt() {
    let mut session = loop_under_test();
    let mut message = files_only_request("Alice");
    if let SignalingMessage::SessionRequest { files_only, .. } = &mut message {
        *files_only = false;
    }
    let (_reply, mut rx) = request_from(&mut session, 1, message);
    assert!(is_reject(&mut rx, RejectReason::NoCompatibleCodecs));
    assert_eq!(status_of(&session), Status::Waiting);
}

#[test]
fn a_files_only_prompt_is_as_exclusive_as_a_cast_prompt() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    let mut session = loop_under_test();
    let (_first, _first_rx) = request_from(&mut session, 1, files_only_request("Alice"));
    let (_second, mut second_rx) = request_from(&mut session, 2, request("Mallory"));
    assert!(is_reject(&mut second_rx, RejectReason::Busy));
    let (_third, mut third_rx) = request_from(&mut session, 3, files_only_request("Mallory"));
    assert!(is_reject(&mut third_rx, RejectReason::Busy));
    assert!(matches!(
        status_of(&session),
        Status::PendingConsent { sender_name, files_only: true, .. } if sender_name == "Alice"
    ));
}

#[test]
fn a_files_only_sender_passes_allow_and_the_code_like_any_other() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    let mut session = loop_under_test();
    let (_reply, mut rx) = request_from(&mut session, CONNECTION, files_only_request("Alice"));
    assert!(session.active.is_empty());

    // Allow alone lets nobody in: the code is next.
    allow(&mut session, false);
    assert!(session.active.is_empty());
    assert_eq!(shown_code(&session).len(), pairing::CODE_DIGITS);
    assert!(matches!(
        rx.try_recv(),
        Ok(SignalingMessage::PairingChallenge { .. })
    ));

    // A wrong code ends the request, as for a cast.
    let (_exchange, message) = CodeExchange::start(Side::Sender, "000000", FINGERPRINT);
    let answer = SignalingMessage::PairingResponse {
        sender_pub_ecdh: message,
        pin_proof: "wrong".to_string(),
    };
    send_from(&mut session, CONNECTION, answer);
    assert!(session.active.is_empty());
    assert!(session.pending.is_empty());
}

fn send_from(session: &mut SessionLoop, number: u64, message: SignalingMessage) {
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(number);
    let (reply, _rx) = ConnectionHandle::for_test(id, 8);
    session.handle_message(incoming(message, &reply, id), &webrtc_tx);
}

#[test]
fn a_remembered_files_only_sender_still_waits_for_allow() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    let mut session = loop_under_test();
    session
        .security
        .paired
        .remember("sender-1", "secret")
        .unwrap();
    let mut message = files_only_request("Alice");
    if let SignalingMessage::SessionRequest { paired, .. } = &mut message {
        *paired = true;
    }
    let (_reply, mut rx) = request_from(&mut session, CONNECTION, message);
    assert!(rx.try_recv().is_err(), "nothing is sent before Allow");
    assert!(session.active.is_empty());
    assert!(matches!(
        status_of(&session),
        Status::PendingConsent {
            files_only: true,
            ..
        }
    ));
}

#[test]
fn a_files_only_session_is_shown_as_one_and_takes_a_place() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    let mut session = loop_under_test();
    session.config.max_screens = 1;
    let _kept = join_files_only(&mut session, 1);
    {
        let tiles = session.tiles.lock().unwrap();
        assert_eq!(tiles.len(), 1, "an open connection is never out of sight");
        assert!(tiles[0].files_only);
        assert!(!tiles[0].audio_only);
        assert!(tiles[0].audio.is_none());
    }
    // It counts like any sender that was let in: the next one is refused.
    let (_late, mut late_rx) = request_from(&mut session, 2, request("Late"));
    assert!(is_reject(&mut late_rx, RejectReason::Busy));
}

/// The person was asked about files. A picture or sound on that session ends
/// it: it cannot be turned into a cast without a new request and a new Allow.
#[test]
fn a_files_only_session_that_offers_a_picture_or_sound_is_ended() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    for offer in [
        "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n",
        "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 97\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n",
        // How bundling writes a live picture: port 0 is not "off".
        "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nm=video 0 UDP/TLS/RTP/SAVPF 96\r\na=bundle-only\r\n",
        "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nM=audio 0 UDP/TLS/RTP/SAVPF 97\r\na=bundle-only\r\n",
        // Nothing to carry a file either.
        "v=0\r\n",
        "v=0\r\nm=application 0 UDP/DTLS/SCTP webrtc-datachannel\r\n",
    ] {
        let mut session = loop_under_test();
        let _kept = join_files_only(&mut session, 1);
        assert_eq!(session.active.len(), 1);
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        session.handle_offer(ConnectionId::for_test(1), offer, &webrtc_tx);
        assert!(session.active.is_empty(), "not ended by: {offer:?}");
        assert!(session.tiles.lock().unwrap().is_empty());
        assert!(matches!(status_of(&session), Status::Failed { .. }));
    }
}

#[test]
fn only_data_sections_pass_for_a_files_only_session() {
    use session::{offer_has_data, offer_has_other_than_data as other};
    assert!(offer_has_data(DATA_ONLY_OFFER));
    assert!(!other(DATA_ONLY_OFFER));
    assert!(!other("v=0\r\n"));
    assert!(other("m=video 9 UDP/TLS/RTP/SAVPF 96\r\n"));
    assert!(other("  m=audio 9 UDP/TLS/RTP/SAVPF 97\r\n"));
    // Port 0 is not "off": with bundling a live section is written so.
    assert!(other(
        "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nm=video 0 UDP/TLS/RTP/SAVPF 96\r\na=bundle-only\r\n"
    ));
    assert!(other("m=video 0 UDP/TLS/RTP/SAVPF 96\r\n"));
    // Odd spelling does not get a section past the check.
    assert!(other("M=video 9 UDP/TLS/RTP/SAVPF 96\r\n"));
    assert!(other("m= video 9 UDP/TLS/RTP/SAVPF 96\r\n"));
    assert!(other("m =audio 9 UDP/TLS/RTP/SAVPF 97\r\n"));
    assert!(other("\tm=text 9 RTP/AVP 98\r\n"));
    assert!(other("m=\r\n"));
    assert!(other("m=applications 9 x\r\n"));
    // Lines that only begin with the letter are not sections.
    assert!(!other("a=mid:0\r\nmaxptime\r\n"));
}

/// The yes was for files. On it, the device gets no question about anything
/// else: it is told the ability is not there.
#[test]
fn a_files_only_session_can_ask_for_files_and_nothing_else() {
    if !openplay_pipeline::data_channels_available() {
        return;
    }
    for kind in ["clipboard", "input", "camera", "notices", "link"] {
        let mut session = loop_under_test();
        let _kept = join_files_only(&mut session, 1);
        let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
        let id = ConnectionId::for_test(1);
        let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
        session.handle_message(
            incoming(ability(kind, AbilityAction::Request), &reply, id),
            &webrtc_tx,
        );
        let Ok(SignalingMessage::Ability(answer)) = rx.try_recv() else {
            panic!("`{kind}` got no answer");
        };
        assert_eq!(
            answer.action,
            AbilityAction::Deny {
                reason: AbilityDenyReason::Unsupported
            },
            "{kind}"
        );
        assert_eq!(
            status_of(&session),
            Status::Waiting,
            "{kind} raised a prompt"
        );
    }
}

/// A Reach ID is given out for a cast. A files-only request through the
/// relay is refused, and nobody is asked.
#[test]
fn a_files_only_request_through_a_relay_is_refused_without_a_prompt() {
    let mut session = loop_under_test();
    session.reach.set_on(true, None);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let id = ConnectionId::for_test(1);
    let (reply, mut rx) = ConnectionHandle::for_test(id, 8);
    let mut message = incoming(files_only_request("Far"), &reply, id);
    message.via_feed = true;
    session.handle_message(message, &webrtc_tx);
    assert!(is_reject(&mut rx, RejectReason::NoCompatibleCodecs));
    assert!(session.pending.is_empty());
    assert_eq!(status_of(&session), Status::Waiting);
}

// ── What the log says ──

/// A refused request for files only is not logged as a refused cast, and a
/// transfer that did not finish says which end stopped it. No line has room
/// for a file name.
#[test]
fn the_log_says_what_was_refused_and_how_a_transfer_stopped() {
    use files::Unfinished;

    assert_eq!(gate::denied_words(false), "User denied the cast");
    let files = gate::denied_words(true);
    assert!(
        files.contains("files") && !files.contains("cast"),
        "{files}"
    );

    let lines = [
        Unfinished::DeclinedHere,
        Unfinished::CancelledHere,
        Unfinished::CancelledBySender,
        Unfinished::Interrupted,
    ]
    .map(Unfinished::words);
    for (at, line) in lines.iter().enumerate() {
        assert!(line.contains("file"), "{line}");
        assert!(!line.contains('{'), "{line}");
        assert!(!lines[..at].contains(line), "{line} is said twice");
    }
    assert!(lines[0].contains("declined here"), "{}", lines[0]);
    assert!(lines[2].contains("sender cancelled"), "{}", lines[2]);
}
