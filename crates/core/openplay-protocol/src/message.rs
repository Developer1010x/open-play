//! `SignalingMessage`: the JSON messages of OpenPlay signaling. Also the size
//! limits that `validate` checks, the name check for what is shown on a prompt,
//! and the ability messages of the v3 envelope.
use serde::{Deserialize, Serialize};

/// All the signaling messages sent over the WebSocket connection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignalingMessage {
    // ── Session negotiation ──
    SessionRequest {
        sender_id: String,
        display_name: String,
        protocol_version: u32,
        capabilities: Capabilities,
        /// The sender already has a saved secret for this receiver.
        #[serde(default)]
        paired: bool,
        /// The sender asks for a session with no picture and no sound, only
        /// data channels ("Quick Send" without a cast). Left out when false,
        /// so a cast request is the same bytes as before. A files-only
        /// sender also sends an empty `video_codecs`: a receiver that does not
        /// know this field then refuses with `NoCompatibleCodecs` before it
        /// asks anyone, and never shows a prompt about a screen.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        files_only: bool,
    },
    SessionAccept {
        receiver_id: String,
        negotiated: NegotiatedParams,
        /// The receiver can carry data channels. The sender puts a data
        /// section in its offer only if this is true: a receiver without the
        /// SCTP elements that is offered one connects and then gets no media
        /// at all. Absent means no.
        #[serde(default)]
        data_channels: bool,
    },
    SessionReject {
        reason: RejectReason,
        /// With `Busy`, when the receiver makes this sender's address wait
        /// after a refused try: the seconds left, rounded up. It tells the
        /// asking address about its own wait only. Left out otherwise, and by
        /// a receiver from before this field, so the sender cannot take its
        /// absence to mean anything. The sender shows it and never acts on
        /// it; it caps what it shows at [`MAX_WAIT_SECS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_secs: Option<u32>,
    },

    // ── Pairing: the approval code ──
    // SPAKE2 messages go in the `*_pub_ecdh` fields.
    PairingChallenge {
        receiver_pub_ecdh: String,
    },
    PairingResponse {
        sender_pub_ecdh: String,
        pin_proof: String,
    },
    PairingConfirm {
        confirm: String,
        receiver_cert_fingerprint: String,
    },

    // ── Authentication (later connections) ──
    AuthChallenge {
        nonce: String,
    },
    AuthResponse {
        nonce: String,
        proof: String,
    },
    AuthConfirm {
        proof: String,
    },

    // ── WebRTC signaling ──
    SdpOffer {
        sdp: String,
    },
    SdpAnswer {
        sdp: String,
    },
    IceCandidate {
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u32>,
    },
    IceComplete,

    // ── Session control ──
    BitrateHint {
        target_kbps: u32,
        reason: BitrateHintReason,
    },
    Ping {
        timestamp_ms: u64,
    },
    Pong {
        timestamp_ms: u64,
        receiver_timestamp_ms: u64,
    },
    SessionEnd {
        reason: SessionEndReason,
    },

    // ── Abilities (protocol v3) ──
    // Everything above is the Session family. This one variant is the Ability
    // family: asking for, allowing, refusing and stopping one ability. The
    // payload of an ability never travels here; it goes over a data channel.
    Ability(AbilityMessage),
}

/// Maximum length of an identifier or display name, in characters.
///
/// The receiver draws `display_name` on screen in every frame. Without a limit
/// it can be used for spoofing, and also to stall the UI thread from the
/// network.
pub const MAX_NAME_CHARS: usize = 64;

/// Maximum size of an SDP blob, in bytes.
pub const MAX_SDP_BYTES: usize = 16 * 1024;

/// Maximum size of an ICE candidate line, in bytes.
pub const MAX_CANDIDATE_BYTES: usize = 1024;

/// Maximum size of a pairing or authentication blob, in bytes.
pub const MAX_PROOF_BYTES: usize = 1024;

/// Highest allowed `sdp_mline_index` of an ICE candidate.
pub const MAX_MLINE_INDEX: u32 = 8;

/// Smallest and largest side of a receiver's screen, in pixels.
pub const MIN_SCREEN_SIDE: u32 = 128;
pub const MAX_SCREEN_SIDE: u32 = 16384;

/// Maximum length of an ability name, in bytes.
pub const MAX_ABILITY_KIND_BYTES: usize = 32;

/// Maximum number of codec names in one capability list.
pub const MAX_CODECS: usize = 16;

/// The longest wait a receiver gives after a refused try, in seconds, and so
/// the most a sender shows for `wait_secs` of a `SessionReject`.
pub const MAX_WAIT_SECS: u32 = 120;

/// Maximum length of a codec name, in characters.
pub const MAX_CODEC_CHARS: usize = 32;

/// Reason for rejecting a message before any state machine sees it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ValidationError(String);

impl SignalingMessage {
    /// Checks that all fields are within their limits.
    ///
    /// Call this just after deserializing a message from the network, before
    /// acting on it. Serde checks only the *shape* of a message, not the size,
    /// and every `String` and `Vec` here is controlled by the attacker. Without
    /// this check the only limit is the WebSocket frame size, which is much
    /// bigger than anything the protocol really needs.
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            SignalingMessage::SessionRequest {
                sender_id,
                display_name,
                capabilities,
                ..
            } => {
                check_name("sender_id", sender_id)?;
                check_name("display_name", display_name)?;
                check_codecs("video_codecs", &capabilities.video_codecs)?;
                check_codecs("audio_codecs", &capabilities.audio_codecs)?;
            }
            SignalingMessage::SessionAccept {
                receiver_id,
                negotiated,
                ..
            } => {
                check_name("receiver_id", receiver_id)?;
                // The sender sizes its picture, and a new monitor, by this.
                if let Some(screen) = &negotiated.screen {
                    let ok = |side: u32| (MIN_SCREEN_SIDE..=MAX_SCREEN_SIDE).contains(&side);
                    if !ok(screen.width) || !ok(screen.height) {
                        return Err(ValidationError(format!(
                            "screen sides must be {MIN_SCREEN_SIDE} to {MAX_SCREEN_SIDE} pixels"
                        )));
                    }
                }
            }
            SignalingMessage::SdpOffer { sdp } | SignalingMessage::SdpAnswer { sdp } => {
                check_len("sdp", sdp.len(), MAX_SDP_BYTES)?;
            }
            SignalingMessage::IceCandidate {
                candidate,
                sdp_mid,
                sdp_mline_index,
            } => {
                check_len("candidate", candidate.len(), MAX_CANDIDATE_BYTES)?;
                // The line goes to webrtcbin as is, so it must look like one.
                if !candidate.starts_with("candidate:")
                    || !candidate.bytes().all(|b| (0x20..=0x7e).contains(&b))
                {
                    return Err(ValidationError(
                        "candidate must start with \"candidate:\" and be printable ASCII"
                            .to_string(),
                    ));
                }
                // A cast has one video and one audio section. Anything big is junk.
                if sdp_mline_index.is_some_and(|i| i > MAX_MLINE_INDEX) {
                    return Err(ValidationError(format!(
                        "sdp_mline_index must be at most {MAX_MLINE_INDEX}"
                    )));
                }
                if let Some(mid) = sdp_mid {
                    check_len("sdp_mid", mid.len(), MAX_NAME_CHARS)?;
                }
            }
            SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                check_len(
                    "receiver_pub_ecdh",
                    receiver_pub_ecdh.len(),
                    MAX_PROOF_BYTES,
                )?;
            }
            SignalingMessage::PairingResponse {
                sender_pub_ecdh,
                pin_proof,
            } => {
                check_len("sender_pub_ecdh", sender_pub_ecdh.len(), MAX_PROOF_BYTES)?;
                check_len("pin_proof", pin_proof.len(), MAX_PROOF_BYTES)?;
            }
            SignalingMessage::PairingConfirm {
                confirm,
                receiver_cert_fingerprint,
            } => {
                check_len("confirm", confirm.len(), MAX_PROOF_BYTES)?;
                check_len(
                    "receiver_cert_fingerprint",
                    receiver_cert_fingerprint.len(),
                    MAX_PROOF_BYTES,
                )?;
            }
            SignalingMessage::AuthChallenge { nonce } => {
                check_len("nonce", nonce.len(), MAX_PROOF_BYTES)?;
            }
            SignalingMessage::AuthResponse { nonce, proof } => {
                check_len("nonce", nonce.len(), MAX_PROOF_BYTES)?;
                check_len("proof", proof.len(), MAX_PROOF_BYTES)?;
            }
            SignalingMessage::AuthConfirm { proof } => {
                check_len("proof", proof.len(), MAX_PROOF_BYTES)?;
            }
            SignalingMessage::Ability(ability) => check_ability_kind(&ability.kind)?,
            SignalingMessage::IceComplete
            | SignalingMessage::SessionReject { .. }
            | SignalingMessage::BitrateHint { .. }
            | SignalingMessage::Ping { .. }
            | SignalingMessage::Pong { .. }
            | SignalingMessage::SessionEnd { .. } => {}
        }
        Ok(())
    }
}

/// Characters which draw nothing or change how the text around them is drawn:
/// controls, bidi overrides and isolates, zero-width and other format
/// characters, line and paragraph separators, private use and tags.
///
/// A name is shown on the Allow prompt, so a name which hides or reorders text
/// can make the person approve the wrong sender.
pub fn is_hidden_or_misleading(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E000}'..='\u{F8FF}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{F0000}'..='\u{10FFFF}')
}

/// Which family of the v3 envelope a message belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Setting up, running and ending a cast.
    Session,
    /// Asking for, allowing, refusing or stopping one ability.
    Ability,
}

impl SignalingMessage {
    /// The family this message belongs to. On the wire the `type` field says
    /// it: `"ability"` is the Ability family, every other value is Session.
    pub fn family(&self) -> Family {
        match self {
            SignalingMessage::Ability(_) => Family::Ability,
            _ => Family::Session,
        }
    }
}

/// One step in asking for an ability: `{"type":"ability","kind":"files","action":"request"}`.
///
/// `kind` is a string and not an enum on purpose. A peer one release ahead may
/// ask for an ability this build has never heard of; that must arrive, so it
/// can be answered with [`AbilityDenyReason::Unsupported`], and not fail to
/// parse and leave the asker waiting. `openplay-abilities` owns the list of
/// names this build knows.
///
/// The same `kind` is the label of the data channel that carries the ability's
/// payload once it is granted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AbilityMessage {
    pub kind: String,
    #[serde(flatten)]
    pub action: AbilityAction,
}

impl AbilityMessage {
    pub fn new(kind: impl Into<String>, action: AbilityAction) -> Self {
        Self {
            kind: kind.into(),
            action,
        }
    }

    /// The answer of a device that cannot do this ability: a request is denied
    /// as [`AbilityDenyReason::Unsupported`], so the asker is never left
    /// waiting. Grant, deny and stop need no answer.
    pub fn unsupported_reply(&self) -> Option<SignalingMessage> {
        matches!(self.action, AbilityAction::Request).then(|| {
            SignalingMessage::Ability(AbilityMessage::new(
                self.kind.clone(),
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Unsupported,
                },
            ))
        })
    }
}

/// What an ability message does: ask, allow, refuse or stop.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AbilityAction {
    /// "I want to use this ability." The other device asks its user.
    Request,
    /// "Allowed." Only now may the data channel for this ability open.
    Grant,
    /// "Not allowed", with the reason. A deny with no reason is read as
    /// [`AbilityDenyReason::Other`].
    Deny {
        #[serde(default)]
        reason: AbilityDenyReason,
    },
    /// "Stop this ability now." Either device may send it, at any time.
    Stop,
    /// An action this build does not know, from a newer peer. It is read, so
    /// that it is not mistaken for a broken message, and then ignored. Never
    /// sent by this build.
    #[serde(other)]
    Unknown,
}

/// Why an ability was refused.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbilityDenyReason {
    /// A person said no.
    Denied,
    /// Another prompt is on screen. Ask again later.
    Busy,
    /// This build does not have the ability, or has it switched off.
    Unsupported,
    /// A reason this build does not know, from a newer peer, or none given.
    /// Whatever it was, the answer is still "no", and the asker stops waiting.
    #[default]
    #[serde(other)]
    Other,
}

/// The data channel label a cast opens before any ability is asked for. It is
/// not an ability, so it is refused as a `kind`. `openplay-pipeline` has the
/// same value as `BASE_CHANNEL_LABEL`; a test there holds the two together.
pub const RESERVED_ABILITY_KIND: &str = "openplay";

/// Checks an ability name: `a-z`, `0-9` and `_`, starting with a letter, at
/// most [`MAX_ABILITY_KIND_BYTES`] long, and not [`RESERVED_ABILITY_KIND`].
///
/// The name is used as a data channel label and may be shown in a prompt, so
/// it gets the same care as a display name: nothing that can hide, wrap or
/// imitate other text.
///
/// **This rule is part of protocol 3.** A message that breaks it is dropped
/// like any other malformed message, with no answer. So the rule can never be
/// loosened without raising `PROTOCOL_VERSION`: an older build would drop the
/// new names in silence and leave the asker waiting.
pub fn check_ability_kind(kind: &str) -> Result<(), ValidationError> {
    check_len("kind", kind.len(), MAX_ABILITY_KIND_BYTES)?;
    if kind == RESERVED_ABILITY_KIND {
        return Err(ValidationError(format!(
            "kind must not be \"{RESERVED_ABILITY_KIND}\", the base channel's name"
        )));
    }
    let mut bytes = kind.bytes();
    let starts_with_letter = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    if !starts_with_letter
        || !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(ValidationError(
            "kind must be lowercase letters, digits and '_', starting with a letter".to_string(),
        ));
    }
    Ok(())
}

/// Rejects a name which is empty, too long, has no visible character, or has
/// control, bidi, zero-width or other hidden characters.
///
/// This is the one rule for every name shown to the user. The sender calls it
/// too, on its own display name. Control characters are not only a display
/// problem: a newline in a name can create fake lines in the receiver's log.
pub fn check_name(field: &str, value: &str) -> Result<(), ValidationError> {
    if value.is_empty() {
        return Err(ValidationError(format!("{field} must not be empty")));
    }
    let chars = value.chars().count();
    if chars > MAX_NAME_CHARS {
        return Err(ValidationError(format!(
            "{field} must be at most {MAX_NAME_CHARS} characters, got {chars}"
        )));
    }
    if value.chars().any(is_hidden_or_misleading) {
        return Err(ValidationError(format!(
            "{field} must not contain control, bidi, zero-width or other hidden characters"
        )));
    }
    if value.trim().is_empty() {
        return Err(ValidationError(format!(
            "{field} must have a visible character"
        )));
    }
    Ok(())
}

fn check_len(field: &str, len: usize, max: usize) -> Result<(), ValidationError> {
    if len > max {
        return Err(ValidationError(format!(
            "{field} must be at most {max} bytes, got {len}"
        )));
    }
    Ok(())
}

fn check_codecs(field: &str, codecs: &[String]) -> Result<(), ValidationError> {
    if codecs.len() > MAX_CODECS {
        return Err(ValidationError(format!(
            "{field} must list at most {MAX_CODECS} codecs, got {}",
            codecs.len()
        )));
    }
    for codec in codecs {
        let chars = codec.chars().count();
        if chars > MAX_CODEC_CHARS {
            return Err(ValidationError(format!(
                "{field} entries must be at most {MAX_CODEC_CHARS} characters, got {chars}"
            )));
        }
    }
    Ok(())
}

/// What the sender says it supports, sent with the session request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Capabilities {
    pub video_codecs: Vec<String>,
    pub audio_codecs: Vec<String>,
    pub max_resolution: Option<Resolution>,
    pub max_framerate: Option<u32>,
    pub supports_cursor: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            video_codecs: vec!["h264".to_string()],
            audio_codecs: vec!["opus".to_string()],
            max_resolution: None,
            max_framerate: Some(60),
            supports_cursor: true,
        }
    }
}

/// Resolution of a screen.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

/// Parameters agreed between sender and receiver.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NegotiatedParams {
    pub video_codec: String,
    pub audio_codec: Option<String>,
    pub max_bitrate_kbps: u32,
    pub framerate: u32,
    /// The receiver's screen in pixels, held sideways, so that the sender can
    /// send a picture which fits it exactly. Absent if the receiver does not
    /// say (older ones, and the desktop receiver, whose window can be any size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<Resolution>,
}

/// Why a session was rejected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    Busy,
    VersionMismatch,
    NoCompatibleCodecs,
    NotPaired,
    Denied,
    /// Approval code did not match.
    WrongCode,
}

/// Why a bitrate hint was sent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BitrateHintReason {
    PacketLoss,
    HighRtt,
    Recovery,
}

/// Why a session was ended.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SessionEndReason {
    UserStopped,
    Error,
    Timeout,
    NetworkLost,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_serialize_session_request() {
        let msg = SignalingMessage::SessionRequest {
            sender_id: "abc-123".to_string(),
            display_name: "My Laptop".to_string(),
            protocol_version: 1,
            capabilities: Capabilities::default(),
            paired: false,
            files_only: false,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("\"type\":\"session_request\""));
        assert!(json.contains("\"sender_id\":\"abc-123\""));

        let deserialized: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, deserialized);
    }

    fn ice(candidate: &str, index: Option<u32>) -> SignalingMessage {
        SignalingMessage::IceCandidate {
            candidate: candidate.to_string(),
            sdp_mid: None,
            sdp_mline_index: index,
        }
    }

    #[test]
    fn names_with_hidden_or_reordering_characters_are_refused() {
        for bad in [
            "Al\u{202E}ice",
            "Al\u{2066}ice",
            "Al\u{200B}ice",
            "Al\u{FEFF}ice",
            "Al\u{2028}ice",
            "Al\u{E000}ice",
            "Al\u{00AD}ice",
            "Al\nice",
            "   ",
            "\u{3000}\u{3000}",
        ] {
            assert!(check_name("n", bad).is_err(), "{bad:?} should be refused");
        }
        assert!(check_name("n", "Alice's Laptop \u{00e9}").is_ok());
        assert!(check_name("n", "\u{5c71}\u{7530}").is_ok());
    }

    #[test]
    fn ice_candidates_are_checked_for_shape_and_index() {
        let good = "candidate:1 1 UDP 2122252543 192.168.1.5 50000 typ host";
        assert!(ice(good, Some(8)).validate().is_ok());
        assert!(ice(good, None).validate().is_ok());
        assert!(ice(good, Some(9)).validate().is_err());
        assert!(ice("a=candidate:1", Some(0)).validate().is_err());
        assert!(ice("candidate:1 \u{e9}", Some(0)).validate().is_err());
        assert!(ice("candidate:1\r\n", Some(0)).validate().is_err());
    }

    #[test]
    fn test_serialize_sdp_offer() {
        let msg = SignalingMessage::SdpOffer {
            sdp: "v=0\r\n...".to_string(),
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("\"type\":\"sdp_offer\""));

        let deserialized: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, deserialized);
    }

    #[test]
    fn test_serialize_ice_candidate() {
        let msg = SignalingMessage::IceCandidate {
            candidate: "candidate:1 1 UDP 2122252543 192.168.1.5 50000 typ host".to_string(),
            sdp_mid: Some("0".to_string()),
            sdp_mline_index: Some(0),
        };
        let json = serde_json::to_string(&msg).unwrap();
        let deserialized: SignalingMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, deserialized);
    }

    #[test]
    fn test_serialize_session_end() {
        let msg = SignalingMessage::SessionEnd {
            reason: SessionEndReason::UserStopped,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("\"reason\":\"user_stopped\""));
    }

    #[test]
    fn test_serialize_all_variants() {
        let messages = vec![
            SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: None,
            },
            SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs: Some(40),
            },
            SignalingMessage::PairingChallenge {
                receiver_pub_ecdh: "key".to_string(),
            },
            SignalingMessage::AuthChallenge {
                nonce: "nonce123".to_string(),
            },
            SignalingMessage::IceComplete,
            SignalingMessage::BitrateHint {
                target_kbps: 4000,
                reason: BitrateHintReason::PacketLoss,
            },
            SignalingMessage::Ping { timestamp_ms: 1000 },
            SignalingMessage::Pong {
                timestamp_ms: 1000,
                receiver_timestamp_ms: 1001,
            },
        ];

        for msg in &messages {
            let json = serde_json::to_string(msg).unwrap();
            let deserialized: SignalingMessage = serde_json::from_str(&json).unwrap();
            assert_eq!(msg, &deserialized);
        }
    }
}
