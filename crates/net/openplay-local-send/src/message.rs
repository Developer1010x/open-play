//! What crosses the socket after the handshake: one JSON object per line, and
//! after a `data` line the raw bytes it announces.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Longest control line, without its line feed.
pub const MAX_CONTROL_LINE: usize = 128 * 1024;

/// Most raw bytes one `data` line may announce.
pub const MAX_DATA_BYTES: usize = 256 * 1024;

/// One file the client wants to send: a plain name, no folder.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileItem {
    pub name: String,
    pub size: u64,
}

// By hand, here and below: a name is the user's.
impl fmt::Debug for FileItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileItem { .. }")
    }
}

/// From the helper program to the app.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMessage {
    /// Start or stop hearing about receivers. Each `on` starts the list anew.
    Look { on: bool },
    /// Ask to send `files` to `peer`. `id` is the client's own name for it.
    Send {
        id: u64,
        peer: String,
        files: Vec<FileItem>,
    },
    /// `len` raw bytes of the file at place `file` follow this line.
    Data { id: u64, file: usize, len: usize },
    /// Take back a send, at any stage.
    Cancel { id: u64 },
}

impl fmt::Debug for ClientMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Look { .. } => "Look",
            Self::Send { .. } => "Send { .. }",
            Self::Data { .. } => "Data { .. }",
            Self::Cancel { .. } => "Cancel",
        })
    }
}

/// From the app to the helper program.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// A receiver, or a new name for one. `id` is random and is good on this
    /// connection only.
    Peer { id: String, name: String },
    /// The receiver is gone.
    PeerGone { id: String },
    /// The person pressed Send: the bytes may come now.
    Ready { id: u64 },
    /// Where a send stands. After any state but `sending` it is over.
    Send {
        id: u64,
        state: SendState,
        /// Bytes the receiver has confirmed, of `total`.
        done: u64,
        total: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
    },
}

impl fmt::Debug for ServerMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Peer { .. } => f.write_str("Peer { .. }"),
            Self::PeerGone { .. } => f.write_str("PeerGone { .. }"),
            Self::Ready { .. } => f.write_str("Ready"),
            Self::Send { state, reason, .. } => write!(f, "Send({state:?}, {reason:?})"),
        }
    }
}

/// Where a send stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendState {
    /// The app has all bytes, and the session with the receiver is under way.
    Sending,
    Sent,
    /// The person at this computer pressed "Do not send".
    Declined,
    Cancelled,
    Failed,
}

/// Why a send failed. A closed list and never a sentence, so that no text
/// with an address in it can get out this way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Another send is open, of this client or of another.
    Busy,
    /// A question was refused or taken back a short while ago.
    Wait,
    /// No receiver by that id, or it is gone.
    NoPeer,
    NoFiles,
    TooManyFiles,
    TooBig,
    /// A name that is not one plain, safe file name.
    BadName,
    /// The bytes stopped coming before all were there.
    Stalled,
    /// The app could not keep the bytes.
    Disk,
    /// The app could not start a session with that receiver now.
    CannotStart,
    /// The session ended with the files not, or not all, sent: refused at the
    /// receiver, not reachable, or lost. The OpenPlay window says which.
    NotSent,
    /// A reason this version does not know.
    #[serde(other)]
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_format_is_pinned() {
        let client = [
            (
                ClientMessage::Look { on: true },
                r#"{"type":"look","on":true}"#,
            ),
            (
                ClientMessage::Send {
                    id: 7,
                    peer: "ab".into(),
                    files: vec![FileItem {
                        name: "a.txt".into(),
                        size: 3,
                    }],
                },
                r#"{"type":"send","id":7,"peer":"ab","files":[{"name":"a.txt","size":3}]}"#,
            ),
            (
                ClientMessage::Data {
                    id: 7,
                    file: 0,
                    len: 3,
                },
                r#"{"type":"data","id":7,"file":0,"len":3}"#,
            ),
            (
                ClientMessage::Cancel { id: 7 },
                r#"{"type":"cancel","id":7}"#,
            ),
        ];
        for (message, text) in client {
            assert_eq!(serde_json::to_string(&message).unwrap(), text);
            assert!(serde_json::from_str::<ClientMessage>(text).unwrap() == message);
        }
        let server = [
            (
                ServerMessage::Peer {
                    id: "ab".into(),
                    name: "Board".into(),
                },
                r#"{"type":"peer","id":"ab","name":"Board"}"#,
            ),
            (
                ServerMessage::PeerGone { id: "ab".into() },
                r#"{"type":"peer_gone","id":"ab"}"#,
            ),
            (ServerMessage::Ready { id: 7 }, r#"{"type":"ready","id":7}"#),
            (
                ServerMessage::Send {
                    id: 7,
                    state: SendState::Failed,
                    done: 0,
                    total: 3,
                    reason: Some(Reason::NoPeer),
                },
                r#"{"type":"send","id":7,"state":"failed","done":0,"total":3,"reason":"no_peer"}"#,
            ),
            (
                ServerMessage::Send {
                    id: 7,
                    state: SendState::Sent,
                    done: 3,
                    total: 3,
                    reason: None,
                },
                r#"{"type":"send","id":7,"state":"sent","done":3,"total":3}"#,
            ),
        ];
        for (message, text) in server {
            assert_eq!(serde_json::to_string(&message).unwrap(), text);
            assert!(serde_json::from_str::<ServerMessage>(text).unwrap() == message);
        }
    }

    #[test]
    fn a_client_message_with_anything_more_is_refused_and_a_path_has_no_place() {
        for bad in [
            r#"{"type":"look","on":true,"x":1}"#,
            r#"{"type":"send","id":1,"peer":"a","files":[],"path":"/etc/passwd"}"#,
            r#"{"type":"send","id":1,"peer":"a","files":[{"name":"a","size":1,"path":"/a"}]}"#,
            r#"{"type":"data","id":-1,"file":0,"len":1}"#,
            r#"{"type":"answer","id":1}"#,
            "[]",
            "",
        ] {
            assert!(serde_json::from_str::<ClientMessage>(bad).is_err(), "{bad}");
        }
        // A newer app may have a reason this client has not heard of.
        assert_eq!(
            serde_json::from_str::<Reason>(r#""new_one""#).unwrap(),
            Reason::Other
        );
    }

    #[test]
    fn no_debug_text_holds_a_name() {
        let item = FileItem {
            name: "secret.txt".into(),
            size: 1,
        };
        let send = ClientMessage::Send {
            id: 1,
            peer: "secret".into(),
            files: vec![item.clone()],
        };
        let peer = ServerMessage::Peer {
            id: "secret".into(),
            name: "secret".into(),
        };
        assert!(!format!("{item:?}{send:?}{peer:?}").contains("secret"));
    }
}
