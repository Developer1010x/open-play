//! Checks the example messages in `tests/wire/` against the Rust types.
//!
//! The same JSON files are meant to be read by other implementations of the
//! protocol (the Android receiver, a browser sender). If this test and theirs
//! both pass on the same files, the two ends agree on the wire format.
//!
//! - `canonical/`: exactly what this crate writes. Read, validate, write back,
//!   and the result must be the same JSON.
//! - `accepted/`: other spellings this crate also reads. `a__as__b.json` must
//!   read as the same message as `canonical/b.json`.
//! - `rejected/`: must be refused, by serde or by `validate()`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use openplay_common::PROTOCOL_VERSION;
use openplay_protocol::{BitrateHintReason, RejectReason, SessionEndReason, SignalingMessage};
use serde_json::Value;

fn wire_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/wire")
        .join(name)
}

/// Every `.json` file in one folder of `tests/wire/`, as (name without
/// extension, text), sorted by name.
fn examples(folder: &str) -> Vec<(String, String)> {
    let dir = wire_dir(folder);
    let mut found = Vec::new();
    for entry in fs::read_dir(&dir).unwrap_or_else(|e| panic!("cannot read {dir:?}: {e}")) {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(&path).unwrap();
            found.push((name, text));
        }
    }
    found.sort();
    assert!(!found.is_empty(), "no examples in {dir:?}");
    found
}

/// Reads one message the way a receiver or sender does: parse, then validate.
fn read(text: &str) -> Result<SignalingMessage, String> {
    let message: SignalingMessage = serde_json::from_str(text).map_err(|e| e.to_string())?;
    message.validate().map_err(|e| e.to_string())?;
    Ok(message)
}

/// What a message is called in the file names. The match has no `_` arm on
/// purpose: adding a variant or a reason stops this file compiling until a
/// name, and so an example, is given for it.
fn kind(message: &SignalingMessage) -> String {
    match message {
        SignalingMessage::SessionRequest { .. } => "session_request".into(),
        SignalingMessage::SessionAccept { .. } => "session_accept".into(),
        SignalingMessage::SessionReject { reason } => format!(
            "session_reject:{}",
            match reason {
                RejectReason::Busy => "busy",
                RejectReason::VersionMismatch => "version_mismatch",
                RejectReason::NoCompatibleCodecs => "no_compatible_codecs",
                RejectReason::NotPaired => "not_paired",
                RejectReason::Denied => "denied",
                RejectReason::WrongCode => "wrong_code",
            }
        ),
        SignalingMessage::PairingChallenge { .. } => "pairing_challenge".into(),
        SignalingMessage::PairingResponse { .. } => "pairing_response".into(),
        SignalingMessage::PairingConfirm { .. } => "pairing_confirm".into(),
        SignalingMessage::AuthChallenge { .. } => "auth_challenge".into(),
        SignalingMessage::AuthResponse { .. } => "auth_response".into(),
        SignalingMessage::AuthConfirm { .. } => "auth_confirm".into(),
        SignalingMessage::SdpOffer { .. } => "sdp_offer".into(),
        SignalingMessage::SdpAnswer { .. } => "sdp_answer".into(),
        SignalingMessage::IceCandidate { .. } => "ice_candidate".into(),
        SignalingMessage::IceComplete => "ice_complete".into(),
        SignalingMessage::BitrateHint { reason, .. } => format!(
            "bitrate_hint:{}",
            match reason {
                BitrateHintReason::PacketLoss => "packet_loss",
                BitrateHintReason::HighRtt => "high_rtt",
                BitrateHintReason::Recovery => "recovery",
            }
        ),
        SignalingMessage::Ping { .. } => "ping".into(),
        SignalingMessage::Pong { .. } => "pong".into(),
        SignalingMessage::SessionEnd { reason } => format!(
            "session_end:{}",
            match reason {
                SessionEndReason::UserStopped => "user_stopped",
                SessionEndReason::Error => "error",
                SessionEndReason::Timeout => "timeout",
                SessionEndReason::NetworkLost => "network_lost",
            }
        ),
    }
}

/// Every kind of message, and every reason, that must have a canonical example.
const EVERY_KIND: &[&str] = &[
    "session_request",
    "session_accept",
    "session_reject:busy",
    "session_reject:version_mismatch",
    "session_reject:no_compatible_codecs",
    "session_reject:not_paired",
    "session_reject:denied",
    "session_reject:wrong_code",
    "pairing_challenge",
    "pairing_response",
    "pairing_confirm",
    "auth_challenge",
    "auth_response",
    "auth_confirm",
    "sdp_offer",
    "sdp_answer",
    "ice_candidate",
    "ice_complete",
    "bitrate_hint:packet_loss",
    "bitrate_hint:high_rtt",
    "bitrate_hint:recovery",
    "ping",
    "pong",
    "session_end:user_stopped",
    "session_end:error",
    "session_end:timeout",
    "session_end:network_lost",
];

#[test]
fn canonical_examples_are_read_and_written_back_unchanged() {
    for (name, text) in examples("canonical") {
        let expected: Value =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: not JSON: {e}"));
        let message = read(&text).unwrap_or_else(|e| panic!("{name}: refused: {e}"));
        let written = serde_json::to_value(&message).unwrap();
        assert_eq!(
            written, expected,
            "{name}: this crate writes the message differently from the example"
        );
    }
}

#[test]
fn canonical_examples_cover_every_message_and_reason() {
    let covered: BTreeSet<String> = examples("canonical")
        .iter()
        .map(|(name, text)| kind(&read(text).unwrap_or_else(|e| panic!("{name}: {e}"))))
        .collect();
    let wanted: BTreeSet<String> = EVERY_KIND.iter().map(|k| k.to_string()).collect();
    assert_eq!(
        covered, wanted,
        "tests/wire/canonical/ and EVERY_KIND must list the same messages"
    );
}

#[test]
fn canonical_session_requests_use_the_current_protocol_version() {
    for (name, text) in examples("canonical") {
        if let SignalingMessage::SessionRequest {
            protocol_version, ..
        } = read(&text).unwrap()
        {
            assert_eq!(
                protocol_version, PROTOCOL_VERSION,
                "{name}: update the examples when PROTOCOL_VERSION changes"
            );
        }
    }
}

#[test]
fn accepted_examples_read_as_their_canonical_message() {
    for (name, text) in examples("accepted") {
        let (_, canonical_name) = name
            .split_once("__as__")
            .unwrap_or_else(|| panic!("{name}: file name must be `<what>__as__<canonical>`"));
        let canonical_path = wire_dir("canonical").join(format!("{canonical_name}.json"));
        let canonical_text = fs::read_to_string(&canonical_path)
            .unwrap_or_else(|e| panic!("{name}: cannot read {canonical_path:?}: {e}"));

        let message = read(&text).unwrap_or_else(|e| panic!("{name}: refused: {e}"));
        let canonical = read(&canonical_text).unwrap();
        assert_eq!(message, canonical, "{name}: reads as a different message");

        // Otherwise the file belongs in canonical/, not here.
        let given: Value = serde_json::from_str(&text).unwrap();
        assert_ne!(
            serde_json::to_value(&message).unwrap(),
            given,
            "{name}: this is already the canonical form"
        );
    }
}

#[test]
fn rejected_examples_are_refused() {
    for (name, text) in examples("rejected") {
        // Still JSON: these test the protocol, not the JSON parser.
        serde_json::from_str::<Value>(&text).unwrap_or_else(|e| panic!("{name}: not JSON: {e}"));
        if let Ok(message) = read(&text) {
            panic!("{name}: should be refused, but was read as {message:?}");
        }
    }
}
