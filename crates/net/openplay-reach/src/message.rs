//! What relay and clients say to each other before a pipe exists.
//!
//! Every message is one small JSON text frame. After [`RelayMessage::Paired`] the
//! connection carries binary frames only, and the relay does not look into them.

use crate::ReachId;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// Where a receiver connects, to be given an ID.
pub const PARK_PATH: &str = "/park";

/// Where a sender connects, to use an ID.
pub const CONNECT_PATH: &str = "/connect";

/// The biggest frame relay and clients accept from each other. Same as the limit on
/// a signaling message.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

/// The longest time an ID may be valid. A relay which says more is not believed.
pub const MAX_ID_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the relay pings a parked receiver, unless its operator changes it.
pub const PING_INTERVAL: Duration = Duration::from_secs(30);

/// Relay to client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayMessage {
    /// The receiver is parked, and this is the ID to show.
    Parked {
        id: String,
        ttl_secs: u64,
    },
    /// The other side is there. What follows is the pipe. Always `true`.
    Paired(bool),
    Error(Refusal),
}

/// Why the relay does not go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The ID is unknown, used, expired or malformed. The relay does not say which.
    No,
    /// A limit was reached, or this address had too many wrong IDs. Decided before
    /// the ID is looked at, so it says nothing about the ID.
    Busy,
    /// The parked receiver was not used in time, and must park again.
    Expired,
}

/// Sender to relay, the only message a client ever sends.
#[derive(Serialize, Deserialize)]
pub struct ConnectRequest {
    pub id: String,
}

impl ConnectRequest {
    /// Reads the ID a sender sent. All ways of being wrong look the same.
    pub fn parse(json: &str) -> Option<ReachId> {
        let request: Self = serde_json::from_str(json).ok()?;
        request.id.parse().ok()
    }
}

/// WebSocket limits for both ends. Frames are written at once, not collected, and
/// the write buffer is bounded, so a slow peer stalls its pipe and not our memory.
pub fn web_socket_config(max_frame_bytes: usize) -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(max_frame_bytes),
        max_frame_size: Some(max_frame_bytes),
        write_buffer_size: 0,
        max_write_buffer_size: 2 * max_frame_bytes + 1024,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON is the contract between an app and a relay of another age.
    #[test]
    fn the_json_does_not_change() {
        let parked = RelayMessage::Parked {
            id: "0000-0000-000".into(),
            ttl_secs: 900,
        };
        for (message, json) in [
            (
                parked,
                r#"{"parked":{"id":"0000-0000-000","ttl_secs":900}}"#,
            ),
            (RelayMessage::Paired(true), r#"{"paired":true}"#),
            (RelayMessage::Error(Refusal::No), r#"{"error":"no"}"#),
            (RelayMessage::Error(Refusal::Busy), r#"{"error":"busy"}"#),
            (
                RelayMessage::Error(Refusal::Expired),
                r#"{"error":"expired"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&message).unwrap(), json);
            assert_eq!(serde_json::from_str::<RelayMessage>(json).unwrap(), message);
        }
    }

    #[test]
    fn only_a_well_formed_id_is_read() {
        assert!(ConnectRequest::parse(r#"{"id":"0000-0000-000"}"#).is_some());
        for bad in [
            "",
            "0000-0000-000",
            r#"{"id":"0000-0000-001"}"#,
            r#"{"id":7}"#,
            r#"{}"#,
        ] {
            assert!(ConnectRequest::parse(bad).is_none(), "{bad}");
        }
    }
}
