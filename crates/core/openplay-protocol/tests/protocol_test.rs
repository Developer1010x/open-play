//! Tests of the wire format and the state machines: JSON round trips, allowed
//! and refused transitions, message-to-event mapping, the limits of `validate`,
//! and the ability messages.
use openplay_protocol::{
    receiver_event_from_message, sender_event_from_message, AbilityAction, AbilityDenyReason,
    AbilityMessage, BitrateHintReason, Capabilities, Family, NegotiatedParams, ReceiverEvent,
    ReceiverStateMachine, RejectReason, Resolution, SenderEvent, SenderState, SenderStateMachine,
    SessionEndReason, SignalingMessage, MAX_ABILITY_KIND_BYTES, MAX_CANDIDATE_BYTES, MAX_CODECS,
    MAX_NAME_CHARS, MAX_SDP_BYTES,
};

// ── Message serialization ──────────────────────────────────────────────────────

#[test]
fn session_accept_roundtrip() {
    let msg = SignalingMessage::SessionAccept {
        receiver_id: "rx-42".to_string(),
        negotiated: NegotiatedParams {
            video_codec: "h264".to_string(),
            audio_codec: Some("opus".to_string()),
            max_bitrate_kbps: 6000,
            framerate: 30,
            screen: None,
        },
        data_channels: true,
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains("\"type\":\"session_accept\""));
    let back: SignalingMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(msg, back);
}

#[test]
fn session_reject_all_reasons() {
    for reason in [
        RejectReason::Busy,
        RejectReason::VersionMismatch,
        RejectReason::NoCompatibleCodecs,
        RejectReason::NotPaired,
        RejectReason::Denied,
    ] {
        let msg = SignalingMessage::SessionReject {
            reason,
            wait_secs: None,
        };
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

/// A refusal with no wait is the same bytes as before the field, and a
/// refusal from a receiver without the field still parses.
#[test]
fn a_reject_without_a_wait_does_not_mention_it() {
    let msg = SignalingMessage::SessionReject {
        reason: RejectReason::Busy,
        wait_secs: None,
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert_eq!(json, r#"{"type":"session_reject","reason":"busy"}"#);
    let back: SignalingMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(msg, back);
}

#[test]
fn a_reject_with_a_wait_round_trips() {
    let msg = SignalingMessage::SessionReject {
        reason: RejectReason::Busy,
        wait_secs: Some(40),
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert_eq!(
        json,
        r#"{"type":"session_reject","reason":"busy","wait_secs":40}"#
    );
    let back: SignalingMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(msg, back);
    assert!(back.validate().is_ok());
}

/// What a sender from before the field makes of the new refusal: the same
/// message shape without `wait_secs`, which reads the reason and passes over
/// the rest.
#[test]
fn a_reader_without_the_field_still_reads_the_reason() {
    #[derive(serde::Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Before {
        SessionReject { reason: RejectReason },
    }
    let json = r#"{"type":"session_reject","reason":"busy","wait_secs":40}"#;
    let Before::SessionReject { reason } = serde_json::from_str(json).unwrap();
    assert_eq!(reason, RejectReason::Busy);
}

/// The sender caps what it shows, so a number no receiver gives is only read.
#[test]
fn a_wait_too_large_for_any_receiver_is_still_read() {
    let json = r#"{"type":"session_reject","reason":"busy","wait_secs":4294967295}"#;
    let back: SignalingMessage = serde_json::from_str(json).unwrap();
    assert_eq!(
        back,
        SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: Some(u32::MAX),
        }
    );
}

#[test]
fn pairing_messages_roundtrip() {
    let msgs = vec![
        SignalingMessage::PairingChallenge {
            receiver_pub_ecdh: "base64key==".to_string(),
        },
        SignalingMessage::PairingResponse {
            sender_pub_ecdh: "senderkey==".to_string(),
            pin_proof: "proof123".to_string(),
        },
        SignalingMessage::PairingConfirm {
            confirm: "conf".to_string(),
            receiver_cert_fingerprint: "AA:BB:CC".to_string(),
        },
    ];
    for msg in msgs {
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

#[test]
fn auth_messages_roundtrip() {
    let msgs = vec![
        SignalingMessage::AuthChallenge {
            nonce: "nonce-xyz".to_string(),
        },
        SignalingMessage::AuthResponse {
            nonce: "nonce-xyz".to_string(),
            proof: "hmac-proof".to_string(),
        },
        SignalingMessage::AuthConfirm {
            proof: "server-proof".to_string(),
        },
    ];
    for msg in msgs {
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

#[test]
fn sdp_answer_roundtrip() {
    let msg = SignalingMessage::SdpAnswer {
        sdp: "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\n".to_string(),
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains("\"type\":\"sdp_answer\""));
    let back: SignalingMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(msg, back);
}

#[test]
fn ice_complete_roundtrip() {
    let msg = SignalingMessage::IceComplete;
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains("\"type\":\"ice_complete\""));
    let back: SignalingMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(msg, back);
}

#[test]
fn bitrate_hint_all_reasons() {
    for reason in [
        BitrateHintReason::PacketLoss,
        BitrateHintReason::HighRtt,
        BitrateHintReason::Recovery,
    ] {
        let msg = SignalingMessage::BitrateHint {
            target_kbps: 3000,
            reason,
        };
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

#[test]
fn ping_pong_roundtrip() {
    let ping = SignalingMessage::Ping {
        timestamp_ms: 99_999,
    };
    let pong = SignalingMessage::Pong {
        timestamp_ms: 99_999,
        receiver_timestamp_ms: 100_001,
    };
    for msg in [ping, pong] {
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

#[test]
fn session_end_all_reasons() {
    for reason in [
        SessionEndReason::UserStopped,
        SessionEndReason::Error,
        SessionEndReason::Timeout,
        SessionEndReason::NetworkLost,
    ] {
        let msg = SignalingMessage::SessionEnd { reason };
        let json = serde_json::to_string(&msg).unwrap();
        let back: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }
}

#[test]
fn capabilities_default_has_h264() {
    let caps = Capabilities::default();
    assert!(caps.video_codecs.contains(&"h264".to_string()));
    assert!(!caps.audio_codecs.is_empty());
    assert_eq!(caps.max_framerate, Some(60));
    assert!(caps.supports_cursor);
}

#[test]
fn resolution_roundtrip() {
    let res = Resolution {
        width: 3840,
        height: 2160,
    };
    let json = serde_json::to_string(&res).unwrap();
    let back: Resolution = serde_json::from_str(&json).unwrap();
    assert_eq!(back.width, 3840);
    assert_eq!(back.height, 2160);
}

// ── State machine – sender ─────────────────────────────────────────────────────

#[test]
fn sender_cancel_from_discovering() {
    let mut sm = SenderStateMachine::new();
    sm.transition(&SenderEvent::StartDiscovery).unwrap();
    sm.transition(&SenderEvent::Cancel).unwrap();
    assert_eq!(sm.state(), SenderState::Idle);
}

#[test]
fn sender_timeout_from_connecting() {
    let mut sm = SenderStateMachine::new();
    sm.transition(&SenderEvent::StartDiscovery).unwrap();
    sm.transition(&SenderEvent::ReceiverSelected).unwrap();
    sm.transition(&SenderEvent::Timeout).unwrap();
    assert_eq!(sm.state(), SenderState::Idle);
}

#[test]
fn sender_pairing_failed_resets_to_idle() {
    let mut sm = SenderStateMachine::new();
    sm.transition(&SenderEvent::StartDiscovery).unwrap();
    sm.transition(&SenderEvent::ReceiverSelected).unwrap();
    sm.transition(&SenderEvent::NeedsPairing).unwrap();
    sm.transition(&SenderEvent::PairingFailed).unwrap();
    assert_eq!(sm.state(), SenderState::Idle);
}

#[test]
fn sender_auth_failed_resets_to_idle() {
    let mut sm = SenderStateMachine::new();
    sm.transition(&SenderEvent::StartDiscovery).unwrap();
    sm.transition(&SenderEvent::ReceiverSelected).unwrap();
    sm.transition(&SenderEvent::Connected).unwrap();
    sm.transition(&SenderEvent::AuthFailed).unwrap();
    assert_eq!(sm.state(), SenderState::Idle);
}

#[test]
fn sender_connection_lost_from_streaming() {
    let mut sm = SenderStateMachine::new();
    sm.transition(&SenderEvent::StartDiscovery).unwrap();
    sm.transition(&SenderEvent::ReceiverSelected).unwrap();
    sm.transition(&SenderEvent::Connected).unwrap();
    sm.transition(&SenderEvent::Authenticated).unwrap();
    sm.transition(&SenderEvent::StreamStarted).unwrap();
    sm.transition(&SenderEvent::ConnectionLost).unwrap();
    assert_eq!(sm.state(), SenderState::Disconnecting);
}

#[test]
fn sender_invalid_transition_contains_state_names() {
    let mut sm = SenderStateMachine::new();
    let err = sm.transition(&SenderEvent::StreamStarted).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("Idle"));
    assert!(msg.contains("StreamStarted"));
}

#[test]
fn sender_default_equals_new() {
    let a = SenderStateMachine::new();
    let b = SenderStateMachine::default();
    assert_eq!(a.state(), b.state());
}

// ── State machine – receiver ───────────────────────────────────────────────────

#[test]
fn receiver_stop_advertising() {
    let mut sm = ReceiverStateMachine::new();
    sm.transition(&ReceiverEvent::StartAdvertising).unwrap();
    sm.transition(&ReceiverEvent::StopAdvertising).unwrap();
    assert_eq!(sm.state(), openplay_protocol::ReceiverState::Idle);
}

#[test]
fn receiver_rejected_connection_returns_to_advertising() {
    let mut sm = ReceiverStateMachine::new();
    sm.transition(&ReceiverEvent::StartAdvertising).unwrap();
    sm.transition(&ReceiverEvent::IncomingConnection).unwrap();
    sm.transition(&ReceiverEvent::Rejected).unwrap();
    assert_eq!(sm.state(), openplay_protocol::ReceiverState::Advertising);
}

#[test]
fn receiver_pairing_failed_returns_to_advertising() {
    let mut sm = ReceiverStateMachine::new();
    sm.transition(&ReceiverEvent::StartAdvertising).unwrap();
    sm.transition(&ReceiverEvent::IncomingConnection).unwrap();
    sm.transition(&ReceiverEvent::NeedsPairing).unwrap();
    sm.transition(&ReceiverEvent::PairingFailed).unwrap();
    assert_eq!(sm.state(), openplay_protocol::ReceiverState::Advertising);
}

#[test]
fn receiver_auth_failed_returns_to_advertising() {
    let mut sm = ReceiverStateMachine::new();
    sm.transition(&ReceiverEvent::StartAdvertising).unwrap();
    sm.transition(&ReceiverEvent::IncomingConnection).unwrap();
    sm.transition(&ReceiverEvent::AlreadyPaired).unwrap();
    sm.transition(&ReceiverEvent::AuthFailed).unwrap();
    assert_eq!(sm.state(), openplay_protocol::ReceiverState::Advertising);
}

#[test]
fn receiver_signaling_failed_returns_to_advertising() {
    let mut sm = ReceiverStateMachine::new();
    sm.transition(&ReceiverEvent::StartAdvertising).unwrap();
    sm.transition(&ReceiverEvent::IncomingConnection).unwrap();
    sm.transition(&ReceiverEvent::AlreadyPaired).unwrap();
    sm.transition(&ReceiverEvent::Authenticated).unwrap();
    sm.transition(&ReceiverEvent::SignalingFailed).unwrap();
    assert_eq!(sm.state(), openplay_protocol::ReceiverState::Advertising);
}

#[test]
fn receiver_invalid_transition_errors() {
    let mut sm = ReceiverStateMachine::new();
    assert!(sm.transition(&ReceiverEvent::Disconnected).is_err());
}

// ── Message-to-event mapping ───────────────────────────────────────────────────

#[test]
fn sender_event_from_session_accept() {
    let msg = SignalingMessage::SessionAccept {
        receiver_id: "r".to_string(),
        negotiated: NegotiatedParams {
            video_codec: "h264".to_string(),
            audio_codec: None,
            max_bitrate_kbps: 4000,
            framerate: 30,
            screen: None,
        },
        data_channels: false,
    };
    assert_eq!(
        sender_event_from_message(&msg),
        Some(SenderEvent::Authenticated)
    );
}

#[test]
fn sender_event_from_session_end() {
    let msg = SignalingMessage::SessionEnd {
        reason: SessionEndReason::NetworkLost,
    };
    assert_eq!(
        sender_event_from_message(&msg),
        Some(SenderEvent::ConnectionLost)
    );
}

#[test]
fn sender_event_from_pairing_challenge() {
    let msg = SignalingMessage::PairingChallenge {
        receiver_pub_ecdh: "key".to_string(),
    };
    assert_eq!(
        sender_event_from_message(&msg),
        Some(SenderEvent::NeedsPairing)
    );
}

#[test]
fn sender_event_none_for_sdp_offer() {
    let msg = SignalingMessage::SdpOffer {
        sdp: "v=0".to_string(),
    };
    assert_eq!(sender_event_from_message(&msg), None);
}

#[test]
fn receiver_event_from_session_request() {
    let msg = SignalingMessage::SessionRequest {
        sender_id: "s".to_string(),
        display_name: "Laptop".to_string(),
        protocol_version: 1,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    assert_eq!(
        receiver_event_from_message(&msg),
        Some(ReceiverEvent::IncomingConnection)
    );
}

#[test]
fn receiver_event_from_session_end() {
    let msg = SignalingMessage::SessionEnd {
        reason: SessionEndReason::Error,
    };
    assert_eq!(
        receiver_event_from_message(&msg),
        Some(ReceiverEvent::ConnectionLost)
    );
}

#[test]
fn receiver_event_none_for_pairing_response() {
    let msg = SignalingMessage::PairingResponse {
        sender_pub_ecdh: "k".to_string(),
        pin_proof: "p".to_string(),
    };
    assert_eq!(receiver_event_from_message(&msg), None);
}

// ─── Message validation ───────────────────────────────────────────────────────
//
// `validate` is the check between the network and all code which trusts a
// message. Serde checks the shape but not the size, and every String and Vec
// here is controlled by the attacker. So these limits really matter, they are
// not cosmetic.

fn request_with_name(name: &str) -> SignalingMessage {
    SignalingMessage::SessionRequest {
        sender_id: "sender".to_string(),
        display_name: name.to_string(),
        protocol_version: 1,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    }
}

#[test]
fn validate_accepts_an_ordinary_session_request() {
    assert!(request_with_name("Living Room TV").validate().is_ok());
}

#[test]
fn validate_rejects_an_over_long_display_name() {
    let name = "n".repeat(MAX_NAME_CHARS + 1);
    let err = request_with_name(&name).validate().unwrap_err();
    assert!(
        err.to_string().contains("display_name"),
        "the error should name the offending field: {err}"
    );
}

#[test]
fn validate_accepts_a_display_name_of_exactly_the_limit() {
    let name = "n".repeat(MAX_NAME_CHARS);
    assert!(request_with_name(&name).validate().is_ok());
}

#[test]
fn validate_counts_characters_not_bytes() {
    // A multi-byte name at the character limit is still within any byte limit.
    // So a byte-based check would wrongly allow much longer names, and a UI
    // counting graphemes would then disagree with the protocol.
    let name = "é".repeat(MAX_NAME_CHARS);
    assert!(name.len() > MAX_NAME_CHARS, "precondition: multi-byte");
    assert!(request_with_name(&name).validate().is_ok());

    let too_long = "é".repeat(MAX_NAME_CHARS + 1);
    assert!(request_with_name(&too_long).validate().is_err());
}

#[test]
fn validate_rejects_an_empty_display_name() {
    assert!(request_with_name("").validate().is_err());
}

#[test]
fn validate_rejects_control_characters_in_a_name() {
    // With a newline in the name, one can fake lines in the receiver's structured log.
    let err = request_with_name("Living Room\nWARN forged")
        .validate()
        .unwrap_err();
    assert!(err.to_string().contains("control"), "{err}");
}

#[test]
fn validate_rejects_an_oversized_sdp() {
    let sdp = "v".repeat(MAX_SDP_BYTES + 1);
    assert!(SignalingMessage::SdpOffer { sdp: sdp.clone() }
        .validate()
        .is_err());
    assert!(SignalingMessage::SdpAnswer { sdp }.validate().is_err());
}

#[test]
fn validate_accepts_a_realistic_sdp() {
    let sdp = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n".to_string();
    assert!(SignalingMessage::SdpOffer { sdp }.validate().is_ok());
}

#[test]
fn validate_rejects_an_oversized_ice_candidate() {
    let candidate = "c".repeat(MAX_CANDIDATE_BYTES + 1);
    let msg = SignalingMessage::IceCandidate {
        candidate,
        sdp_mid: None,
        sdp_mline_index: Some(0),
    };
    assert!(msg.validate().is_err());
}

#[test]
fn validate_rejects_too_many_codecs() {
    let msg = SignalingMessage::SessionRequest {
        sender_id: "sender".to_string(),
        display_name: "Sender".to_string(),
        protocol_version: 1,
        capabilities: Capabilities {
            video_codecs: vec!["h264".to_string(); MAX_CODECS + 1],
            ..Capabilities::default()
        },
        paired: false,
        files_only: false,
    };
    assert!(msg.validate().is_err());
}

#[test]
fn a_cast_request_does_not_mention_files_only() {
    // A cast request must stay the same bytes, so that nothing which reads it
    // (an older receiver, the Android app) sees a difference.
    let msg = SignalingMessage::SessionRequest {
        sender_id: "sender".to_string(),
        display_name: "Sender".to_string(),
        protocol_version: 3,
        capabilities: Capabilities {
            video_codecs: vec!["h264".to_string()],
            ..Capabilities::default()
        },
        paired: false,
        files_only: false,
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert!(!json.contains("files_only"), "{json}");
    // And a request without the field, which is what every sender sent before
    // it existed, reads as a cast request.
    match serde_json::from_str::<SignalingMessage>(&json).expect("it parses") {
        SignalingMessage::SessionRequest { files_only, .. } => assert!(!files_only),
        other => panic!("expected a session request, got {other:?}"),
    }
}

#[test]
fn a_files_only_request_has_no_codecs_and_round_trips() {
    let msg = SignalingMessage::SessionRequest {
        sender_id: "sender".to_string(),
        display_name: "Sender".to_string(),
        protocol_version: 3,
        capabilities: Capabilities {
            video_codecs: Vec::new(),
            audio_codecs: Vec::new(),
            ..Capabilities::default()
        },
        paired: false,
        files_only: true,
    };
    msg.validate().expect("no codec is not an error");
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains(r#""files_only":true"#), "{json}");
    assert_eq!(
        serde_json::from_str::<SignalingMessage>(&json).unwrap(),
        msg
    );
    // What a receiver that does not know the field goes by: no H.264 offered.
    match msg {
        SignalingMessage::SessionRequest { capabilities, .. } => {
            assert!(capabilities.video_codecs.is_empty())
        }
        _ => unreachable!(),
    }
}

#[test]
fn validate_passes_messages_that_carry_no_unbounded_fields() {
    // Nothing to limit in these, and they must not get rejected by mistake.
    for msg in [
        SignalingMessage::IceComplete,
        SignalingMessage::Ping { timestamp_ms: 1 },
        SignalingMessage::Pong {
            timestamp_ms: 1,
            receiver_timestamp_ms: 2,
        },
        SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        },
        SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: None,
        },
    ] {
        assert!(msg.validate().is_ok(), "{msg:?} should validate");
    }
}

// ── Abilities (protocol v3) ────────────────────────────────────────────────────

fn ability(kind: &str, action: AbilityAction) -> SignalingMessage {
    SignalingMessage::Ability(AbilityMessage::new(kind, action))
}

fn read(json: &str) -> Result<SignalingMessage, String> {
    let message: SignalingMessage = serde_json::from_str(json).map_err(|e| e.to_string())?;
    message.validate().map_err(|e| e.to_string())?;
    Ok(message)
}

/// The exact JSON of each ability message. Another implementation writes
/// these by hand, so the shape is pinned here and not only round-tripped.
#[test]
fn ability_messages_have_a_fixed_wire_shape() {
    let cases = [
        (
            ability("files", AbilityAction::Request),
            r#"{"type":"ability","kind":"files","action":"request"}"#,
        ),
        (
            ability("files", AbilityAction::Grant),
            r#"{"type":"ability","kind":"files","action":"grant"}"#,
        ),
        (
            ability("clipboard", AbilityAction::Stop),
            r#"{"type":"ability","kind":"clipboard","action":"stop"}"#,
        ),
        (
            ability(
                "files",
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Denied,
                },
            ),
            r#"{"type":"ability","kind":"files","action":"deny","reason":"denied"}"#,
        ),
        (
            ability(
                "files",
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Busy,
                },
            ),
            r#"{"type":"ability","kind":"files","action":"deny","reason":"busy"}"#,
        ),
        (
            ability(
                "files",
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Unsupported,
                },
            ),
            r#"{"type":"ability","kind":"files","action":"deny","reason":"unsupported"}"#,
        ),
    ];
    for (message, json) in cases {
        assert_eq!(serde_json::to_string(&message).unwrap(), json);
        assert_eq!(read(json).unwrap(), message);
        assert_eq!(message.family(), Family::Ability);
    }
}

#[test]
fn every_other_message_is_in_the_session_family() {
    for message in [
        SignalingMessage::IceComplete,
        SignalingMessage::Ping { timestamp_ms: 1 },
        SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        },
    ] {
        assert_eq!(message.family(), Family::Session);
    }
}

/// A peer one release ahead may ask for an ability this build does not have.
/// The request must still be read, so that it can be answered.
#[test]
fn an_ability_this_build_does_not_know_is_still_read() {
    let json = r#"{"type":"ability","kind":"something_new_2","action":"request"}"#;
    let message = read(json).unwrap();
    assert_eq!(message, ability("something_new_2", AbilityAction::Request));
}

#[test]
fn a_malformed_ability_message_is_refused() {
    let too_long = format!(
        r#"{{"type":"ability","kind":"{}","action":"request"}}"#,
        "a".repeat(MAX_ABILITY_KIND_BYTES + 1)
    );
    for json in [
        r#"{"type":"ability","action":"request"}"#,
        r#"{"type":"ability","kind":"files"}"#,
        r#"{"type":"ability","kind":"openplay","action":"request"}"#,
        r#"{"type":"ability","kind":"second-screen","action":"request"}"#,
        r#"{"type":"ability","kind":"","action":"request"}"#,
        r#"{"type":"ability","kind":"Files","action":"request"}"#,
        r#"{"type":"ability","kind":"my files","action":"request"}"#,
        r#"{"type":"ability","kind":"2files","action":"request"}"#,
        too_long.as_str(),
    ] {
        assert!(read(json).is_err(), "should be refused: {json}");
    }
}

/// A newer peer may send an action or a deny reason this build has never
/// heard of. Both must be read. A message that fails to parse is dropped with
/// no answer, and a dropped deny leaves the asker waiting for ever.
#[test]
fn an_action_or_reason_from_a_newer_version_is_read_not_dropped() {
    assert_eq!(
        read(r#"{"type":"ability","kind":"files","action":"deny","reason":"timeout"}"#).unwrap(),
        ability(
            "files",
            AbilityAction::Deny {
                reason: AbilityDenyReason::Other
            }
        )
    );
    assert_eq!(
        read(r#"{"type":"ability","kind":"files","action":"deny"}"#).unwrap(),
        ability(
            "files",
            AbilityAction::Deny {
                reason: AbilityDenyReason::Other
            }
        )
    );
    let unknown = read(r#"{"type":"ability","kind":"files","action":"pause","until":5}"#).unwrap();
    assert_eq!(unknown, ability("files", AbilityAction::Unknown));
    // Read, then ignored: it is never answered.
    let SignalingMessage::Ability(message) = unknown else {
        unreachable!()
    };
    assert_eq!(message.unsupported_reply(), None);
}

#[test]
fn a_name_at_the_length_limit_is_accepted() {
    let kind = "a".repeat(MAX_ABILITY_KIND_BYTES);
    assert!(ability(&kind, AbilityAction::Request).validate().is_ok());
}

/// Only a request is answered. Answering a grant, deny or stop would let two
/// builds bounce messages off each other.
#[test]
fn only_a_request_gets_the_unsupported_answer() {
    let request = AbilityMessage::new("files", AbilityAction::Request);
    assert_eq!(
        request.unsupported_reply(),
        Some(ability(
            "files",
            AbilityAction::Deny {
                reason: AbilityDenyReason::Unsupported
            }
        ))
    );
    for action in [
        AbilityAction::Grant,
        AbilityAction::Stop,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Busy,
        },
    ] {
        assert_eq!(
            AbilityMessage::new("files", action).unsupported_reply(),
            None
        );
    }
}

/// What lets an old and a new build refuse each other cleanly: a build that
/// only knows protocol 2 must still be able to read a newer session request,
/// see the number, and answer `version_mismatch`. So the request keeps exactly
/// the fields it had in protocol 2. Never rename or remove one, and add one
/// only if a reader may ignore it.
#[test]
fn a_session_request_keeps_the_fields_a_protocol_2_build_reads() {
    let request = SignalingMessage::SessionRequest {
        sender_id: "abc-123".to_string(),
        display_name: "My Laptop".to_string(),
        protocol_version: 3,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    let json = serde_json::to_value(&request).unwrap();
    let mut fields: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "capabilities",
            "display_name",
            "paired",
            "protocol_version",
            "sender_id",
            "type"
        ]
    );
    assert_eq!(json["type"], "session_request");
}

/// A receiver says whether it can carry data channels. If it does not say,
/// the answer is no: a sender that offered a data section to a receiver
/// without the SCTP elements would get a cast that connects and shows nothing.
#[test]
fn an_accept_that_does_not_mention_data_channels_means_no() {
    let json = r#"{"type":"session_accept","receiver_id":"rx","negotiated":
        {"video_codec":"h264","audio_codec":null,"max_bitrate_kbps":6000,"framerate":30}}"#;
    let SignalingMessage::SessionAccept { data_channels, .. } = read(json).unwrap() else {
        panic!("expected a session accept");
    };
    assert!(!data_channels);

    let json = json.replace(
        r#""receiver_id":"rx""#,
        r#""receiver_id":"rx","data_channels":true"#,
    );
    let SignalingMessage::SessionAccept { data_channels, .. } = read(&json).unwrap() else {
        panic!("expected a session accept");
    };
    assert!(data_channels);
}
