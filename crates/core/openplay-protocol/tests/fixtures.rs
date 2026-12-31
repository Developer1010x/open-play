//! Shared wire vectors in `fixtures/protocol/`, which the Kotlin port must also
//! pass (see `fixtures/README.md`).
//!
//! Each test builds its file from what the Rust code does now and compares it
//! with the saved one, so a change to `message.rs` without new fixtures fails
//! here. `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-protocol fixtures`
//! writes the files instead.

use openplay_common::PROTOCOL_VERSION;
use openplay_protocol::{
    check_name, AbilityAction, AbilityDenyReason, AbilityMessage, BitrateHintReason, Capabilities,
    Family, NegotiatedParams, RejectReason, Resolution, SessionEndReason, SignalingMessage,
    MAX_ABILITY_KIND_BYTES, MAX_CANDIDATE_BYTES, MAX_CODECS, MAX_CODEC_CHARS, MAX_MLINE_INDEX,
    MAX_NAME_CHARS, MAX_PROOF_BYTES, MAX_SDP_BYTES,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

// ── Writing and comparing ──────────────────────────────────────────────────────

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = format!(
        "OPENPLAY_WRITE_FIXTURES=1 cargo test -p {} fixtures",
        env!("CARGO_PKG_NAME")
    );
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fresh).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/{name} ({e}). Write it with: {regenerate}")
        });
    if saved == fresh {
        return;
    }
    let (saved_cases, fresh_cases) = (&saved["cases"], &fresh["cases"]);
    // Bounded: when only something outside "cases" differs, every index
    // compares equal and an open range would never end.
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    let first = (0..len(saved_cases).max(len(fresh_cases)))
        .find(|&i| saved_cases.get(i) != fresh_cases.get(i))
        .filter(|_| saved_cases.is_array());
    let detail = match first {
        Some(i) if saved_cases.get(i).is_some() || fresh_cases.get(i).is_some() => format!(
            "first difference in case {i}:\n  saved: {}\n  now:   {}",
            saved_cases.get(i).unwrap_or(&Value::Null),
            fresh_cases.get(i).unwrap_or(&Value::Null)
        ),
        _ => "the difference is outside \"cases\"".to_string(),
    };
    panic!(
        "fixtures/{name} no longer matches what the Rust code does; {detail}\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

fn wire(message: &SignalingMessage) -> String {
    serde_json::to_string(message).unwrap()
}

// ── Coverage: a new variant does not compile until it has a vector ─────────────

/// Index of every variant. No `_` arm: a new variant is a compile error here.
fn message_variant(message: &SignalingMessage) -> usize {
    use SignalingMessage::*;
    match message {
        SessionRequest { .. } => 0,
        SessionAccept { .. } => 1,
        SessionReject { .. } => 2,
        PairingChallenge { .. } => 3,
        PairingResponse { .. } => 4,
        PairingConfirm { .. } => 5,
        AuthChallenge { .. } => 6,
        AuthResponse { .. } => 7,
        AuthConfirm { .. } => 8,
        SdpOffer { .. } => 9,
        SdpAnswer { .. } => 10,
        IceCandidate { .. } => 11,
        IceComplete => 12,
        BitrateHint { .. } => 13,
        Ping { .. } => 14,
        Pong { .. } => 15,
        SessionEnd { .. } => 16,
        Ability(_) => 17,
    }
}
const MESSAGE_VARIANTS: usize = 18;

fn reject_reason(reason: &RejectReason) -> usize {
    use RejectReason::*;
    match reason {
        Busy => 0,
        VersionMismatch => 1,
        NoCompatibleCodecs => 2,
        NotPaired => 3,
        Denied => 4,
        WrongCode => 5,
    }
}
const REJECT_REASONS: usize = 6;

fn bitrate_reason(reason: &BitrateHintReason) -> usize {
    use BitrateHintReason::*;
    match reason {
        PacketLoss => 0,
        HighRtt => 1,
        Recovery => 2,
    }
}
const BITRATE_REASONS: usize = 3;

fn end_reason(reason: &SessionEndReason) -> usize {
    use SessionEndReason::*;
    match reason {
        UserStopped => 0,
        Error => 1,
        Timeout => 2,
        NetworkLost => 3,
    }
}
const END_REASONS: usize = 4;

/// `Unknown` is never sent by this build, so it is covered in `inputs.json`.
fn ability_action(action: &AbilityAction) -> Option<usize> {
    match action {
        AbilityAction::Request => Some(0),
        AbilityAction::Grant => Some(1),
        AbilityAction::Stop => Some(2),
        AbilityAction::Deny { reason } => Some(
            3 + match reason {
                AbilityDenyReason::Denied => 0,
                AbilityDenyReason::Busy => 1,
                AbilityDenyReason::Unsupported => 2,
                AbilityDenyReason::Other => 3,
            },
        ),
        AbilityAction::Unknown => None,
    }
}
const ABILITY_ACTIONS: usize = 7;

fn assert_covered(what: &str, seen: &BTreeSet<usize>, count: usize) {
    let missing: Vec<usize> = (0..count).filter(|i| !seen.contains(i)).collect();
    assert!(
        missing.is_empty() && seen.iter().all(|&i| i < count),
        "fixtures/protocol/messages.json: {what} indexes {missing:?} have no vector \
         (or the count {count} is stale); add a case to messages()"
    );
}

// ── messages.json ─────────────────────────────────────────────────────────────

fn hex(byte: &str, bytes: usize) -> String {
    byte.repeat(bytes)
}

fn messages() -> Vec<(&'static str, SignalingMessage)> {
    use SignalingMessage as M;
    let ability = |action| M::Ability(AbilityMessage::new("files", action));
    let mut cases = vec![
        (
            "session_request",
            M::SessionRequest {
                sender_id: "openplay-0123456789abcdef0123456789abcdef".into(),
                display_name: "Alice's Laptop".into(),
                protocol_version: PROTOCOL_VERSION,
                capabilities: Capabilities::default(),
                paired: false,
                files_only: false,
            },
        ),
        (
            "session_request_paired_video_only",
            M::SessionRequest {
                sender_id: "openplay-fedcba9876543210fedcba9876543210".into(),
                display_name: "\u{5c71}\u{7530} \u{1f600}".into(),
                protocol_version: PROTOCOL_VERSION,
                capabilities: Capabilities {
                    video_codecs: vec!["h264".into()],
                    audio_codecs: vec![],
                    max_resolution: Some(Resolution {
                        width: 1920,
                        height: 1080,
                    }),
                    max_framerate: None,
                    supports_cursor: false,
                },
                paired: true,
                files_only: false,
            },
        ),
        (
            // No codec, as the sender writes it (`files_only` in message.rs).
            "session_request_files_only",
            M::SessionRequest {
                sender_id: "openplay-0123456789abcdef0123456789abcdef".into(),
                display_name: "Alice's Laptop".into(),
                protocol_version: PROTOCOL_VERSION,
                capabilities: Capabilities {
                    video_codecs: vec![],
                    audio_codecs: vec![],
                    max_resolution: None,
                    max_framerate: None,
                    supports_cursor: false,
                },
                paired: false,
                files_only: true,
            },
        ),
        (
            "session_accept_with_sound_and_data_channels",
            M::SessionAccept {
                receiver_id: "Meeting Room".into(),
                negotiated: NegotiatedParams {
                    video_codec: "h264".into(),
                    audio_codec: Some("opus".into()),
                    max_bitrate_kbps: 8000,
                    framerate: 30,
                    screen: None,
                },
                data_channels: true,
            },
        ),
        (
            "session_accept_video_only",
            M::SessionAccept {
                receiver_id: "Meeting Room".into(),
                negotiated: NegotiatedParams {
                    video_codec: "h264".into(),
                    audio_codec: None,
                    max_bitrate_kbps: 4000,
                    framerate: 60,
                    screen: None,
                },
                data_channels: false,
            },
        ),
        (
            "session_accept_with_a_screen",
            M::SessionAccept {
                receiver_id: "Tablet".into(),
                negotiated: NegotiatedParams {
                    video_codec: "h264".into(),
                    audio_codec: None,
                    max_bitrate_kbps: 4096,
                    framerate: 30,
                    screen: Some(Resolution {
                        width: 1280,
                        height: 800,
                    }),
                },
                data_channels: true,
            },
        ),
        (
            "pairing_challenge",
            M::PairingChallenge {
                receiver_pub_ecdh: format!("42{}", hex("ab", 32)),
            },
        ),
        (
            "pairing_response",
            M::PairingResponse {
                sender_pub_ecdh: format!("41{}", hex("cd", 32)),
                pin_proof: hex("01", 32),
            },
        ),
        (
            "pairing_confirm",
            M::PairingConfirm {
                confirm: hex("02", 32),
                receiver_cert_fingerprint: hex("a1", 32),
            },
        ),
        (
            "auth_challenge",
            M::AuthChallenge {
                nonce: hex("3c", 32),
            },
        ),
        (
            "auth_response",
            M::AuthResponse {
                nonce: hex("5e", 32),
                proof: hex("07", 32),
            },
        ),
        (
            "auth_confirm",
            M::AuthConfirm {
                proof: hex("08", 32),
            },
        ),
        (
            "sdp_offer",
            M::SdpOffer {
                sdp: "v=0\r\no=- 1 0 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n".into(),
            },
        ),
        (
            "sdp_answer",
            M::SdpAnswer {
                sdp: "v=0\r\no=- 2 0 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n".into(),
            },
        ),
        (
            "ice_candidate",
            M::IceCandidate {
                candidate: "candidate:1 1 UDP 2122252543 192.168.1.5 50000 typ host".into(),
                sdp_mid: Some("video0".into()),
                sdp_mline_index: Some(0),
            },
        ),
        (
            "ice_candidate_without_mid_or_index",
            M::IceCandidate {
                candidate: "candidate:2 1 UDP 2122187007 fe80::1 50001 typ host".into(),
                sdp_mid: None,
                sdp_mline_index: None,
            },
        ),
        (
            "sdp_offer_string_escaping",
            M::SdpOffer {
                // serde_json escapes C0 controls as lower-case \u00XX (except the
                // short forms \n \t \r \b \f), and leaves DEL, U+0085 and
                // U+2028 raw.
                sdp: "a\u{1f}b\u{7f}c\u{85}d\u{2028}e\"f\\g\nh\ti\u{0}j/k\rl\u{8}m\u{c}n".into(),
            },
        ),
        ("ice_complete", M::IceComplete),
        (
            "ping",
            M::Ping {
                timestamp_ms: 1_700_000_000_123,
            },
        ),
        (
            "pong",
            M::Pong {
                timestamp_ms: 1_700_000_000_123,
                receiver_timestamp_ms: 1_700_000_000_456,
            },
        ),
        ("ability_request", ability(AbilityAction::Request)),
        ("ability_grant", ability(AbilityAction::Grant)),
        ("ability_stop", ability(AbilityAction::Stop)),
    ];
    for (name, reason) in [
        ("session_reject_busy", RejectReason::Busy),
        (
            "session_reject_version_mismatch",
            RejectReason::VersionMismatch,
        ),
        (
            "session_reject_no_compatible_codecs",
            RejectReason::NoCompatibleCodecs,
        ),
        ("session_reject_not_paired", RejectReason::NotPaired),
        ("session_reject_denied", RejectReason::Denied),
        ("session_reject_wrong_code", RejectReason::WrongCode),
    ] {
        cases.push((
            name,
            M::SessionReject {
                reason,
                wait_secs: None,
            },
        ));
    }
    // The wait after a refused try, as the receiver tells it to the address
    // that has to wait.
    cases.push((
        "session_reject_busy_wait",
        M::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: Some(40),
        },
    ));
    for (name, reason) in [
        ("bitrate_hint_packet_loss", BitrateHintReason::PacketLoss),
        ("bitrate_hint_high_rtt", BitrateHintReason::HighRtt),
        ("bitrate_hint_recovery", BitrateHintReason::Recovery),
    ] {
        cases.push((
            name,
            M::BitrateHint {
                target_kbps: 2500,
                reason,
            },
        ));
    }
    for (name, reason) in [
        ("session_end_user_stopped", SessionEndReason::UserStopped),
        ("session_end_error", SessionEndReason::Error),
        ("session_end_timeout", SessionEndReason::Timeout),
        ("session_end_network_lost", SessionEndReason::NetworkLost),
    ] {
        cases.push((name, M::SessionEnd { reason }));
    }
    for (name, reason) in [
        ("ability_deny_denied", AbilityDenyReason::Denied),
        ("ability_deny_busy", AbilityDenyReason::Busy),
        ("ability_deny_unsupported", AbilityDenyReason::Unsupported),
        ("ability_deny_other", AbilityDenyReason::Other),
    ] {
        cases.push((name, ability(AbilityAction::Deny { reason })));
    }
    cases
}

#[test]
fn protocol_message_fixtures() {
    let mut seen = [(); 5].map(|()| BTreeSet::new());
    let mut cases = Vec::new();
    for (name, message) in messages() {
        let text = wire(&message);
        let parsed: SignalingMessage = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, message, "{name} does not round-trip");
        assert_eq!(message.validate(), Ok(()), "{name} must be valid");

        seen[0].insert(message_variant(&message));
        match &message {
            SignalingMessage::SessionReject { reason, .. } => {
                seen[1].insert(reject_reason(reason));
            }
            SignalingMessage::BitrateHint { reason, .. } => {
                seen[2].insert(bitrate_reason(reason));
            }
            SignalingMessage::SessionEnd { reason } => {
                seen[3].insert(end_reason(reason));
            }
            SignalingMessage::Ability(ability) => {
                seen[4].extend(ability_action(&ability.action));
            }
            _ => {}
        }
        let family = match message.family() {
            Family::Session => "session",
            Family::Ability => "ability",
        };
        cases.push(json!({ "name": name, "family": family, "wire": text }));
    }
    assert_covered("SignalingMessage", &seen[0], MESSAGE_VARIANTS);
    assert_covered("RejectReason", &seen[1], REJECT_REASONS);
    assert_covered("BitrateHintReason", &seen[2], BITRATE_REASONS);
    assert_covered("SessionEndReason", &seen[3], END_REASONS);
    assert_covered("AbilityAction/AbilityDenyReason", &seen[4], ABILITY_ACTIONS);

    check_fixture(
        "protocol/messages.json",
        json!({
            "about": "Every SignalingMessage as Rust sends it. `wire` is the exact text \
                      (serde_json::to_string). Each must parse back to the same message \
                      and pass validate().",
            "protocol_version": PROTOCOL_VERSION,
            "cases": cases,
        }),
    );
}

// ── inputs.json ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum Expect {
    Accepted,
    Refused,
}

/// The abilities the receiver has (`FILES_CHANNEL_LABEL` in
/// `crates/abilities/openplay-abilities/src/quick_send/channel.rs:20`). Not
/// imported: `openplay-abilities` depends on this crate.
const RECEIVER_ABILITIES: [&str; 1] = ["files"];

/// What the receiver answers to an input on its own, and when:
/// - `before_allow`: the gate's checks on a session request, made before any
///   prompt (`handle_session_request` in
///   `crates/apps/openplay-receiver/src/net/gate.rs`). A files-only request
///   needs no codec there and asks the user, so it has no fixed answer. The
///   Android receiver refuses such a request instead (`Gate.kt`), so this file
///   gives no reply for one: the two receivers differ on it;
/// - `after_admit`: an ability request for a kind the receiver lacks, answered
///   only on a connection whose session was admitted. With no admitted session
///   every ability message is ignored (`crates/apps/openplay-receiver/src/net/files.rs:210-220`).
///
/// A request for an ability the receiver has asks its user, so it has no fixed answer.
fn receiver_reply(message: &SignalingMessage) -> Option<(&'static str, SignalingMessage)> {
    match message {
        SignalingMessage::SessionRequest {
            protocol_version,
            capabilities,
            files_only,
            ..
        } => {
            let reason = if *protocol_version != PROTOCOL_VERSION {
                RejectReason::VersionMismatch
            } else if *files_only {
                return None;
            } else if !capabilities.video_codecs.iter().any(|c| c == "h264") {
                RejectReason::NoCompatibleCodecs
            } else {
                return None;
            };
            Some((
                "before_allow",
                SignalingMessage::SessionReject {
                    reason,
                    wait_secs: None,
                },
            ))
        }
        SignalingMessage::Ability(ability)
            if !RECEIVER_ABILITIES.contains(&ability.kind.as_str()) =>
        {
            ability
                .unsupported_reply()
                .map(|reply| ("after_admit", reply))
        }
        _ => None,
    }
}

fn request(display_name: &str) -> String {
    json!({
        "type": "session_request",
        "sender_id": "openplay-0123456789abcdef0123456789abcdef",
        "display_name": display_name,
        "protocol_version": PROTOCOL_VERSION,
        "capabilities": {
            "video_codecs": ["h264"], "audio_codecs": ["opus"],
            "max_resolution": null, "max_framerate": 60, "supports_cursor": true
        },
        "paired": false
    })
    .to_string()
}

fn with_field(base: &str, field: &str, value: Value) -> String {
    let mut v: Value = serde_json::from_str(base).unwrap();
    v[field] = value;
    v.to_string()
}

fn inputs() -> Vec<(&'static str, Expect, &'static str, String)> {
    use Expect::*;
    let caps = |video: Value, audio: Value| {
        with_field(
            &request("Alice"),
            "capabilities",
            json!({"video_codecs": video, "audio_codecs": audio, "supports_cursor": true}),
        )
    };
    let candidate = |line: String, index: Value| {
        json!({"type": "ice_candidate", "candidate": line, "sdp_mid": "0", "sdp_mline_index": index})
            .to_string()
    };
    let host = "candidate:1 1 UDP 2122252543 192.168.1.5 50000 typ host";
    let ability =
        |kind: &str| json!({"type": "ability", "kind": kind, "action": "request"}).to_string();
    let filled =
        |prefix: &str, total: usize| format!("{prefix}{}", "a".repeat(total - prefix.len()));
    vec![
        // ── Refused while parsing: serde rejects the shape ──
        ("no_type", Refused, "the \"type\" tag is required", r#"{"timestamp_ms":1}"#.into()),
        ("unknown_type", Refused, "unknown \"type\"", r#"{"type":"session_hijack"}"#.into()),
        ("type_in_wrong_case", Refused, "\"type\" is snake_case and case-sensitive", r#"{"type":"SessionEnd","reason":"user_stopped"}"#.into()),
        ("missing_required_field", Refused, "timestamp_ms is required", r#"{"type":"ping"}"#.into()),
        ("number_as_string", Refused, "timestamp_ms must be a JSON number", r#"{"type":"ping","timestamp_ms":"1"}"#.into()),
        ("negative_u64", Refused, "timestamp_ms is unsigned", r#"{"type":"ping","timestamp_ms":-1}"#.into()),
        ("u32_overflow", Refused, "target_kbps is a u32", r#"{"type":"bitrate_hint","target_kbps":4294967296,"reason":"recovery"}"#.into()),
        ("unknown_reject_reason", Refused, "enum values are a closed set", r#"{"type":"session_reject","reason":"exploded"}"#.into()),
        ("reject_reason_in_wrong_case", Refused, "enum values are snake_case and case-sensitive", r#"{"type":"session_reject","reason":"BUSY"}"#.into()),
        ("unknown_end_reason", Refused, "enum values are a closed set", r#"{"type":"session_end","reason":"bored"}"#.into()),
        ("null_required_string", Refused, "receiver_pub_ecdh must be a string", r#"{"type":"pairing_challenge","receiver_pub_ecdh":null}"#.into()),
        ("renamed_field", Refused, "a misspelt field is a missing field", r#"{"type":"auth_confirm","prf":"ab"}"#.into()),
        ("ability_without_kind", Refused, "kind is required", r#"{"type":"ability","action":"request"}"#.into()),
        ("ability_without_action", Refused, "action is required", r#"{"type":"ability","kind":"files"}"#.into()),
        ("duplicate_field", Refused, "serde refuses a repeated key (\"duplicate field\")", r#"{"type":"ping","timestamp_ms":1,"timestamp_ms":2}"#.into()),
        ("enum_reason_as_index", Refused, "a reason is a string, never an index", r#"{"type":"session_end","reason":0}"#.into()),
        ("enum_reason_null", Refused, "a reason is required and not null", r#"{"type":"session_end","reason":null}"#.into()),
        ("u64_negative_zero", Refused, "-0 is not an unsigned integer to serde_json", r#"{"type":"ping","timestamp_ms":-0}"#.into()),
        ("u64_with_fraction", Refused, "1.0 is a float, not an integer", r#"{"type":"ping","timestamp_ms":1.0}"#.into()),
        ("u64_with_exponent", Refused, "1e3 is a float, not an integer", r#"{"type":"ping","timestamp_ms":1e3}"#.into()),
        ("paired_null", Refused, "paired may be missing, but not null", with_field(&request("Alice"), "paired", Value::Null)),
        ("reject_wait_negative", Refused, "wait_secs is unsigned", r#"{"type":"session_reject","reason":"busy","wait_secs":-1}"#.into()),
        ("reject_wait_over_u32", Refused, "wait_secs is a u32", r#"{"type":"session_reject","reason":"busy","wait_secs":4294967296}"#.into()),
        ("reject_wait_as_string", Refused, "wait_secs must be a JSON number", r#"{"type":"session_reject","reason":"busy","wait_secs":"40"}"#.into()),
        ("files_only_null", Refused, "files_only may be missing, but not null", with_field(&request("Alice"), "files_only", Value::Null)),
        ("lone_surrogate_escape", Refused, "\\ud800 with no low surrogate is not a string", request("SURROGATE").replace("SURROGATE", r"\ud800")),
        // ── Refused by validate(): within the shape, outside the limits ──
        ("display_name_empty", Refused, "names must not be empty", request("")),
        ("display_name_65_chars", Refused, "names are at most 64 characters", request(&"a".repeat(MAX_NAME_CHARS + 1))),
        ("display_name_65_emoji", Refused, "length is in code points; 65 > 64", request(&"\u{1f600}".repeat(MAX_NAME_CHARS + 1))),
        ("display_name_bidi_override", Refused, "U+202E reorders text on the prompt", request("Al\u{202E}ecila")),
        ("display_name_newline", Refused, "control characters", request("Alice\nBob")),
        ("display_name_only_spaces", Refused, "a name needs a visible character", request("   ")),
        ("display_name_ideographic_spaces", Refused, "U+3000 is White_Space", request("\u{3000}\u{3000}")),
        ("sender_id_65_chars", Refused, "sender_id uses the name rule", with_field(&request("Alice"), "sender_id", json!("x".repeat(MAX_NAME_CHARS + 1)))),
        ("too_many_codecs", Refused, "at most 16 codecs", caps(json!(vec!["h264"; MAX_CODECS + 1]), json!([]))),
        ("codec_name_too_long", Refused, "codec names at most 32 characters", caps(json!(["h264"]), json!(["o".repeat(MAX_CODEC_CHARS + 1)]))),
        ("receiver_id_zero_width", Refused, "receiver_id uses the name rule", json!({"type": "session_accept", "receiver_id": "Room\u{200B}1", "negotiated": {"video_codec": "h264", "audio_codec": null, "max_bitrate_kbps": 4000, "framerate": 30}}).to_string()),
        ("sdp_offer_over_limit", Refused, "SDP is at most 16384 bytes", json!({"type": "sdp_offer", "sdp": "v".repeat(MAX_SDP_BYTES + 1)}).to_string()),
        ("sdp_answer_over_limit", Refused, "SDP is at most 16384 bytes", json!({"type": "sdp_answer", "sdp": "v".repeat(MAX_SDP_BYTES + 1)}).to_string()),
        ("candidate_over_limit", Refused, "a candidate is at most 1024 bytes", candidate(filled("candidate:", MAX_CANDIDATE_BYTES + 1), json!(0))),
        ("candidate_without_prefix", Refused, "must start with \"candidate:\"", candidate(format!("a={host}"), json!(0))),
        ("candidate_not_ascii", Refused, "printable ASCII only", candidate("candidate:1 \u{e9}".into(), json!(0))),
        ("candidate_with_crlf", Refused, "printable ASCII only", candidate(format!("{host}\r\n"), json!(0))),
        ("candidate_mline_index_9", Refused, "sdp_mline_index is at most 8", candidate(host.into(), json!(MAX_MLINE_INDEX + 1))),
        ("candidate_mid_65_bytes", Refused, "sdp_mid is at most 64 bytes", json!({"type": "ice_candidate", "candidate": host, "sdp_mid": "m".repeat(MAX_NAME_CHARS + 1), "sdp_mline_index": 0}).to_string()),
        ("pairing_challenge_over_limit", Refused, "pairing blobs are at most 1024 bytes", json!({"type": "pairing_challenge", "receiver_pub_ecdh": "a".repeat(MAX_PROOF_BYTES + 1)}).to_string()),
        ("pin_proof_over_limit", Refused, "pairing blobs are at most 1024 bytes", json!({"type": "pairing_response", "sender_pub_ecdh": "ab", "pin_proof": "a".repeat(MAX_PROOF_BYTES + 1)}).to_string()),
        ("auth_nonce_over_limit", Refused, "auth blobs are at most 1024 bytes", json!({"type": "auth_challenge", "nonce": "a".repeat(MAX_PROOF_BYTES + 1)}).to_string()),
        ("ability_kind_reserved", Refused, "\"openplay\" is the base channel", ability("openplay")),
        ("ability_kind_upper_case", Refused, "kind is lower case", ability("Files")),
        ("ability_kind_starts_with_digit", Refused, "kind starts with a letter", ability("1files")),
        ("ability_kind_with_dash", Refused, "kind is [a-z0-9_]", ability("files-x")),
        ("ability_kind_empty", Refused, "kind starts with a letter", ability("")),
        ("ability_kind_33_bytes", Refused, "kind is at most 32 bytes", ability(&"k".repeat(MAX_ABILITY_KIND_BYTES + 1))),
        // ── Accepted: the boundaries and the lenient reads ──
        ("display_name_64_emoji", Accepted, "64 code points, 128 UTF-16 units", request(&"\u{1f600}".repeat(MAX_NAME_CHARS))),
        ("display_name_spaces_kept", Accepted, "names are checked, never trimmed or rewritten", request("  Alice  ")),
        ("unknown_field_ignored", Accepted, "unknown fields are ignored, never refused", with_field(&request("Alice"), "from_the_future", json!({"x": 1}))),
        ("type_not_first", Accepted, "the tag may be anywhere in the object", r#"{"reason":"timeout","type":"session_end"}"#.into()),
        ("missing_paired_is_false", Accepted, "paired defaults to false", r#"{"type":"session_request","sender_id":"s","display_name":"Alice","protocol_version":3,"capabilities":{"video_codecs":["h264"],"audio_codecs":[],"supports_cursor":true}}"#.into()),
        ("missing_data_channels_is_false", Accepted, "data_channels defaults to false", r#"{"type":"session_accept","receiver_id":"Room","negotiated":{"video_codec":"h264","max_bitrate_kbps":4000,"framerate":30}}"#.into()),
        ("missing_options_are_null", Accepted, "a missing Option is null", r#"{"type":"ice_candidate","candidate":"candidate:1 1 UDP 1 10.0.0.1 9 typ host"}"#.into()),
        ("codecs_at_limit", Accepted, "16 codecs of 32 characters", caps(json!([vec!["h264".to_string()], vec!["c".repeat(MAX_CODEC_CHARS); MAX_CODECS - 1]].concat()), json!([]))),
        ("sdp_at_limit", Accepted, "exactly 16384 bytes", json!({"type": "sdp_offer", "sdp": "v".repeat(MAX_SDP_BYTES)}).to_string()),
        ("candidate_at_limit", Accepted, "exactly 1024 bytes, index 8", candidate(filled("candidate:", MAX_CANDIDATE_BYTES), json!(MAX_MLINE_INDEX))),
        ("proof_at_limit", Accepted, "exactly 1024 bytes", json!({"type": "auth_confirm", "proof": "a".repeat(MAX_PROOF_BYTES)}).to_string()),
        ("proof_upper_case_hex", Accepted, "the wire does not check hex case; pairing.rs accepts both", json!({"type": "auth_confirm", "proof": "AB".repeat(32)}).to_string()),
        ("ability_unknown_action", Accepted, "read as \"unknown\" and ignored", r#"{"type":"ability","kind":"files","action":"teleport"}"#.into()),
        ("ability_deny_without_reason", Accepted, "read as reason \"other\"", r#"{"type":"ability","kind":"files","action":"deny"}"#.into()),
        ("ability_deny_unknown_reason", Accepted, "read as reason \"other\"", r#"{"type":"ability","kind":"files","action":"deny","reason":"tired"}"#.into()),
        ("ability_kind_at_limit", Accepted, "32 bytes", ability(&format!("k_9{}", "k".repeat(MAX_ABILITY_KIND_BYTES - 3)))),
        ("ability_unknown_kind", Accepted, "a kind this build lacks is answered deny/unsupported", ability("teleport")),
        ("reject_wait_null", Accepted, "a null wait_secs is no wait", r#"{"type":"session_reject","reason":"busy","wait_secs":null}"#.into()),
        ("reject_wait_at_u32_max", Accepted, "read whole; the sender caps what it shows at 120", r#"{"type":"session_reject","reason":"busy","wait_secs":4294967295}"#.into()),
        ("reject_wait_with_another_reason", Accepted, "read, and the sender ignores it: only busy has a wait", r#"{"type":"session_reject","reason":"denied","wait_secs":40}"#.into()),
        ("ice_complete_extra_fields_ignored", Accepted, "unknown fields are ignored on a unit variant too", r#"{"type":"ice_complete","x":1,"y":[2]}"#.into()),
        ("enum_action_as_index_rust_quirk", Accepted, "serde reads an internally tagged enum's index: action 1 is grant; never sent, Kotlin may refuse it (README)", r#"{"type":"ability","kind":"files","action":1}"#.into()),
        ("struct_as_array_rust_quirk", Accepted, "serde reads a struct from an array of its fields in order; never sent, Kotlin may refuse it (README)", with_field(&request("Alice"), "capabilities", json!([["h264"], [], null, null, true]))),
        ("array_form_rust_quirk", Accepted, "serde also reads [type, fields in order]; never sent, Kotlin may refuse it (README)", r#"["ping",1]"#.into()),
        // ── Accepted by the wire, refused by the receiver's gate before Allow ──
        ("older_protocol_version", Accepted, "receiver answers version_mismatch", with_field(&request("Alice"), "protocol_version", json!(PROTOCOL_VERSION - 1))),
        ("newer_protocol_version", Accepted, "receiver answers version_mismatch", with_field(&request("Alice"), "protocol_version", json!(PROTOCOL_VERSION + 1))),
        ("no_h264", Accepted, "receiver answers no_compatible_codecs", caps(json!(["vp8"]), json!([]))),
        // A files-only request (`files_only`, Quick Send without a cast) names no codec. This is all of it that a receiver from before that field reads, and its answer is what keeps such a receiver from asking anyone about a screen.
        ("no_codecs", Accepted, "receiver answers no_compatible_codecs and asks nobody; a files-only request relies on it", caps(json!([]), json!([]))),
    ]
}

#[test]
fn protocol_input_fixtures() {
    let mut cases = Vec::new();
    for (name, expect, why, input) in inputs() {
        let mut case = json!({ "name": name, "why": why, "input": input });
        let outcome = match serde_json::from_str::<SignalingMessage>(&input) {
            Err(_) => {
                case["refused_by"] = json!("parse");
                Expect::Refused
            }
            Ok(message) => match message.validate() {
                Err(e) => {
                    case["refused_by"] = json!("validate");
                    case["error"] = json!(e.to_string());
                    Expect::Refused
                }
                Ok(()) => {
                    case["read_as"] = json!(wire(&message));
                    if let Some((when, reply)) = receiver_reply(&message) {
                        case["receiver_reply"] = json!(wire(&reply));
                        case["receiver_reply_when"] = json!(when);
                    }
                    Expect::Accepted
                }
            },
        };
        assert_eq!(outcome, expect, "{name}: {why}");
        case["expect"] = json!(match expect {
            Expect::Accepted => "accepted",
            Expect::Refused => "refused",
        });
        cases.push(case);
    }
    check_fixture(
        "protocol/inputs.json",
        json!({
            "about": "Raw text off the WebSocket. A refused input is dropped with no reply: \
                      `refused_by` is \"parse\" (serde) or \"validate\" (limits, with Rust's \
                      `error`). An accepted one is `read_as` this canonical wire text. \
                      `receiver_reply` is what the receiver sends back by itself, and \
                      `receiver_reply_when` says when: \"before_allow\" (the gate's checks on a \
                      session request, before any prompt) or \"after_admit\" (only on a \
                      connection with an admitted session; with none, ability messages get \
                      no reply at all). Names ending in `_rust_quirk` are Rust leniency \
                      that another implementation may refuse.",
            "protocol_version": PROTOCOL_VERSION,
            "cases": cases,
        }),
    );
}

// ── check_name.json ───────────────────────────────────────────────────────────

fn names() -> Vec<(&'static str, String)> {
    let mut cases: Vec<(&'static str, String)> = vec![
        ("plain", "Alice's Laptop".into()),
        ("latin_accents", "Ren\u{e9}e's PC \u{e9}".into()),
        ("cjk", "\u{5c71}\u{7530}".into()),
        ("empty", String::new()),
        ("one_char", "A".into()),
        ("64_ascii", "a".repeat(64)),
        ("65_ascii", "a".repeat(65)),
        ("64_emoji_128_utf16_units", "\u{1f600}".repeat(64)),
        ("65_emoji", "\u{1f600}".repeat(65)),
        (
            "63_ascii_and_one_emoji",
            format!("{}\u{1f600}", "a".repeat(63)),
        ),
        (
            "combining_mark_counts_as_a_char",
            format!("{}e\u{301}", "a".repeat(62)),
        ),
        (
            "combining_mark_over_limit",
            format!("{}e\u{301}", "a".repeat(63)),
        ),
        ("emoji_variation_selector", "\u{2764}\u{fe0f} Room".into()),
        (
            "emoji_zwj_sequence",
            "\u{1f468}\u{200d}\u{1f469} Room".into(),
        ),
        ("leading_and_trailing_spaces", "  Alice  ".into()),
        ("only_ascii_spaces", "   ".into()),
        ("only_ideographic_spaces", "\u{3000}\u{3000}".into()),
        ("only_nbsp", "\u{a0}".into()),
        ("nbsp_inside", "Alice\u{a0}PC".into()),
        ("only_figure_space", "\u{2007}".into()),
        ("only_hair_space", "\u{200a}".into()),
        ("only_ogham_space", "\u{1680}".into()),
        ("only_math_space", "\u{205f}".into()),
        ("object_replacement_char", "Room \u{fffc}".into()),
        ("cjk_compat_after_private_use", "\u{f900}".into()),
        ("superscript_zero_after_format_block", "x\u{2070}".into()),
    ];
    // One per entry of `is_hidden_or_misleading` (message.rs), both ends of each range.
    for (name, c) in [
        ("tab", '\t'),
        ("newline", '\n'),
        ("nul", '\0'),
        ("del", '\u{7f}'),
        ("c1_next_line", '\u{85}'),
        ("c1_last", '\u{9f}'),
        ("soft_hyphen", '\u{ad}'),
        ("arabic_letter_mark", '\u{61c}'),
        ("mongolian_vowel_separator", '\u{180e}'),
        ("zero_width_space", '\u{200b}'),
        ("right_to_left_mark", '\u{200f}'),
        ("line_separator", '\u{2028}'),
        ("right_to_left_override", '\u{202e}'),
        ("word_joiner", '\u{2060}'),
        ("first_strong_isolate", '\u{2068}'),
        ("nominal_digit_shapes", '\u{206f}'),
        ("byte_order_mark", '\u{feff}'),
        ("interlinear_annotation_anchor", '\u{fff9}'),
        ("interlinear_annotation_terminator", '\u{fffb}'),
        ("private_use_first", '\u{e000}'),
        ("private_use_last", '\u{f8ff}'),
        ("tag_first", '\u{e0000}'),
        ("tag_latin_a", '\u{e0041}'),
        ("tag_last", '\u{e007f}'),
        ("supplementary_private_use_a", '\u{f0000}'),
        ("last_code_point", '\u{10ffff}'),
    ] {
        cases.push((name, format!("Al{c}ice")));
    }
    cases
}

#[test]
fn protocol_check_name_fixtures() {
    let cases: Vec<Value> = names()
        .into_iter()
        .map(|(name, input)| {
            let result = check_name("display_name", &input);
            json!({
                "name": name,
                "input": input,
                "code_points": input.chars().map(|c| format!("U+{:04X}", c as u32)).collect::<Vec<_>>(),
                "chars": input.chars().count(),
                "utf16_units": input.encode_utf16().count(),
                "ok": result.is_ok(),
                "error": result.err().map(|e| e.to_string()),
            })
        })
        .collect();
    check_fixture(
        "protocol/check_name.json",
        json!({
            "about": "check_name(\"display_name\", input) from message.rs. It only accepts or \
                      refuses; it never trims or rewrites. Length is in code points (`chars`), \
                      not UTF-16 units. `error` is Rust's text, for reading only.",
            "max_name_chars": MAX_NAME_CHARS,
            "cases": cases,
        }),
    );
}
