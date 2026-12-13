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
    },
    SessionAccept {
        receiver_id: String,
        negotiated: NegotiatedParams,
    },
    SessionReject {
        reason: RejectReason,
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

/// Maximum number of codec names in one capability list.
pub const MAX_CODECS: usize = 16;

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
            SignalingMessage::SessionAccept { receiver_id, .. } => {
                check_name("receiver_id", receiver_id)?;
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
