//! The messages on the `files` data channel, and how they are written.
//!
//! One data channel message is one frame: a type byte, then the body.
//!
//! | Byte | Frame | Body |
//! |---|---|---|
//! | `0x01` | control | a UTF-8 JSON object with a `t` key, see [`Control`] |
//! | `0x02` | file data | raw bytes of the file in progress, 1 to [`MAX_DATA_BYTES`] |
//!
//! A frame is at most [`MAX_FRAME_BYTES`] long, which is the most one data
//! channel message may carry (`MAX_DATA_MESSAGE_BYTES` in `openplay-pipeline`).
//!
//! A third type, `0x03`, holds compressed file bytes and is read by
//! `block.rs`, only after both ends agreed to it. Here it stays unknown.
//!
//! Anything this module cannot read is an error, and the caller closes the
//! channel: an unknown type byte, an unknown control name, a body that is not
//! what its type says. There is one exception. The reason in a `fail` from the
//! receiver may be one this build does not know; it is read as
//! [`FailCode::Other`], because the transfer is over either way and the sender
//! must not be left waiting.
//!
//! Nothing here touches the disk or the network. `Debug` on these types never
//! shows a file name or a byte of a file.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Longest frame, in bytes: one data channel message.
pub const MAX_FRAME_BYTES: usize = 16 * 1024;

/// Most file bytes in one data frame: a frame less its type byte.
pub const MAX_DATA_BYTES: usize = MAX_FRAME_BYTES - 1;

/// Version of this frame format, sent in every `offer_part`.
pub const FRAME_VERSION: u32 = 1;

const TYPE_CONTROL: u8 = 0x01;
const TYPE_DATA: u8 = 0x02;

/// Why a frame could not be written or read. Never holds any part of the
/// frame: a name or a byte from the peer must not reach a log through an
/// error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("the frame is empty")]
    Empty,
    #[error("the frame is longer than one data channel message")]
    TooLong,
    #[error("unknown frame type")]
    UnknownType,
    #[error("a data frame with no bytes")]
    EmptyData,
    #[error("the control frame is not valid")]
    BadControl,
    #[error("the frame format version is not supported")]
    Version,
    #[error("a compressed block frame is not valid")]
    BadBlock,
}

/// One frame, as read from or written to the channel.
#[derive(Clone, PartialEq, Eq)]
pub enum Frame<'a> {
    Control(Control),
    /// Bytes of the file in progress. Which file is not said here: the channel
    /// is ordered and files go one at a time.
    Data(&'a [u8]),
}

// By hand: a frame holds names and file bytes.
impl std::fmt::Debug for Frame<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Frame::Control(control) => f.debug_tuple("Control").field(control).finish(),
            Frame::Data(bytes) => write!(f, "Data({} bytes)", bytes.len()),
        }
    }
}

impl Frame<'_> {
    /// The bytes to send as one data channel message.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        let out = match self {
            Frame::Control(control) => {
                let mut out = vec![TYPE_CONTROL];
                serde_json::to_writer(&mut out, control).map_err(|_| FrameError::BadControl)?;
                out
            }
            Frame::Data(bytes) => {
                if bytes.is_empty() {
                    return Err(FrameError::EmptyData);
                }
                let mut out = Vec::with_capacity(1 + bytes.len());
                out.push(TYPE_DATA);
                out.extend_from_slice(bytes);
                out
            }
        };
        if out.len() > MAX_FRAME_BYTES {
            return Err(FrameError::TooLong);
        }
        Ok(out)
    }
}

impl<'a> Frame<'a> {
    /// Reads one data channel message.
    pub fn decode(message: &'a [u8]) -> Result<Self, FrameError> {
        if message.len() > MAX_FRAME_BYTES {
            return Err(FrameError::TooLong);
        }
        let (&kind, body) = message.split_first().ok_or(FrameError::Empty)?;
        match kind {
            TYPE_CONTROL => {
                let control: Control =
                    serde_json::from_slice(body).map_err(|_| FrameError::BadControl)?;
                if let Control::OfferPart { v, .. } = &control {
                    if *v != FRAME_VERSION {
                        return Err(FrameError::Version);
                    }
                }
                Ok(Frame::Control(control))
            }
            TYPE_DATA if body.is_empty() => Err(FrameError::EmptyData),
            TYPE_DATA => Ok(Frame::Data(body)),
            _ => Err(FrameError::UnknownType),
        }
    }
}

/// A control message. The comment on each says which device sends it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Control {
    /// Sender: some of the files it wants to send. A long list is split over
    /// several parts, numbered from 0, because one frame is small.
    OfferPart {
        v: u32,
        seq: u32,
        files: Vec<FileEntry>,
        /// The compressed formats the sender can write, in part 0 only.
        /// Left out when it does not offer compression.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        z: Vec<String>,
    },
    /// Sender: the list is complete. `count` and `total` are checked against
    /// the parts that arrived.
    OfferEnd { count: u32, total: u64 },
    /// Receiver: a person accepted the offer. File bytes may follow now.
    /// `z` names the compressed format the sender may use, one it offered.
    Accept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z: Option<String>,
    },
    /// Receiver: a person declined. Nothing was written.
    Decline,
    /// Sender: data frames for file `index` follow.
    FileBegin { index: u32 },
    /// Sender: file `index` is complete.
    FileEnd { index: u32 },
    /// Receiver: file bytes written so far in this transfer, all files
    /// together. The sender keeps its unconfirmed bytes under a limit.
    Ack { bytes: u64 },
    /// Receiver: file `index` arrived whole, matched its checksum and is in
    /// place.
    FileOk { index: u32 },
    /// Receiver: every file is in place.
    Done,
    /// Either: stop this transfer now.
    Cancel,
    /// Receiver: the transfer is over, with the reason.
    Fail { reason: FailCode },
}

impl Control {
    /// The name on the wire, for logs and errors. Never a field.
    pub fn name(&self) -> &'static str {
        match self {
            Control::OfferPart { .. } => "offer_part",
            Control::OfferEnd { .. } => "offer_end",
            Control::Accept { .. } => "accept",
            Control::Decline => "decline",
            Control::FileBegin { .. } => "file_begin",
            Control::FileEnd { .. } => "file_end",
            Control::Ack { .. } => "ack",
            Control::FileOk { .. } => "file_ok",
            Control::Done => "done",
            Control::Cancel => "cancel",
            Control::Fail { .. } => "fail",
        }
    }
}

// By hand: an offer holds the sender's file names.
impl std::fmt::Debug for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Why the receiver ended a transfer. A fixed list: never text from the peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailCode {
    /// The offer was refused before anyone was asked: too many files, too
    /// big, or a name that is not acceptable.
    Offer,
    /// Another transfer is open on the receiver.
    Busy,
    /// More bytes than announced.
    Overrun,
    /// Fewer bytes than announced.
    Short,
    /// The checksum did not match.
    BadChecksum,
    /// No byte arrived for too long.
    Stalled,
    /// The file could not be written: no room, or a disk error.
    Disk,
    /// The sender broke the order of messages.
    Protocol,
    /// A compressed block could not be restored.
    BadCompressedBlock,
    /// A reason this build does not know, from a newer receiver.
    #[serde(other)]
    Other,
}

/// One file in an offer.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Where the file goes, as names from the top folder down: `["a.txt"]`,
    /// or `["Photos", "2026", "a.jpg"]`. Never a string with separators. The
    /// receiver checks every name; nothing here is trusted.
    pub path: Vec<String>,
    /// Exact size in bytes.
    pub size: u64,
    /// SHA-256 of the contents, as 64 lowercase hex digits on the wire.
    #[serde(with = "hex32")]
    pub sha256: [u8; 32],
}

// By hand: the path was chosen by the sender.
impl std::fmt::Debug for FileEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileEntry { .. }")
    }
}

/// A 32-byte value as exactly 64 lowercase hex digits.
mod hex32 {
    use serde::{Deserialize, Deserializer, Serializer};

    const DIGITS: &[u8; 16] = b"0123456789abcdef";

    /// Writes the 32 bytes as 64 lower-case hex digits.
    pub fn serialize<S: Serializer>(bytes: &[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(64);
        for byte in bytes {
            text.push(DIGITS[usize::from(byte >> 4)] as char);
            text.push(DIGITS[usize::from(byte & 0x0f)] as char);
        }
        serializer.serialize_str(&text)
    }

    /// Reads exactly 64 hex digits into 32 bytes; anything else is an error.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(deserializer)?;
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return Err(serde::de::Error::custom("not 64 hex digits"));
        }
        let mut out = [0u8; 32];
        for (index, byte) in out.iter_mut().enumerate() {
            let high = nibble(digits[2 * index]).ok_or_else(bad)?;
            let low = nibble(digits[2 * index + 1]).ok_or_else(bad)?;
            *byte = (high << 4) | low;
        }
        Ok(out)
    }

    fn nibble(digit: u8) -> Option<u8> {
        match digit {
            b'0'..=b'9' => Some(digit - b'0'),
            b'a'..=b'f' => Some(digit - b'a' + 10),
            _ => None,
        }
    }

    fn bad<E: serde::de::Error>() -> E {
        E::custom("not 64 hex digits")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &[&str], size: u64, fill: u8) -> FileEntry {
        FileEntry {
            path: path.iter().map(|part| part.to_string()).collect(),
            size,
            sha256: [fill; 32],
        }
    }

    fn every_control() -> Vec<Control> {
        vec![
            Control::OfferPart {
                v: FRAME_VERSION,
                seq: 0,
                files: vec![
                    entry(&["a.txt"], 5, 0xab),
                    entry(&["Photos", "2026", "b.jpg"], 0, 0x00),
                ],
                z: Vec::new(),
            },
            Control::OfferEnd { count: 2, total: 5 },
            Control::Accept { z: None },
            Control::Accept {
                z: Some("ppmo2".into()),
            },
            Control::Decline,
            Control::FileBegin { index: 0 },
            Control::FileEnd { index: 0 },
            Control::Ack { bytes: u64::MAX },
            Control::FileOk { index: 1 },
            Control::Done,
            Control::Cancel,
            Control::Fail {
                reason: FailCode::BadChecksum,
            },
        ]
    }

    #[test]
    fn every_control_message_survives_a_round_trip() {
        for control in every_control() {
            let frame = Frame::Control(control.clone());
            let bytes = frame.encode().unwrap();
            assert_eq!(bytes[0], 0x01);
            assert_eq!(Frame::decode(&bytes).unwrap(), frame);
        }
    }

    /// Another implementation writes these by hand, so the exact text is
    /// pinned here and not only round-tripped.
    #[test]
    fn control_messages_have_a_fixed_wire_shape() {
        let json = |control: Control| {
            String::from_utf8(Frame::Control(control).encode().unwrap()[1..].to_vec()).unwrap()
        };
        assert_eq!(json(Control::Accept { z: None }), r#"{"t":"accept"}"#);
        assert_eq!(
            json(Control::Accept {
                z: Some("ppmo2".into())
            }),
            r#"{"t":"accept","z":"ppmo2"}"#
        );
        assert_eq!(
            json(Control::FileBegin { index: 3 }),
            r#"{"t":"file_begin","index":3}"#
        );
        assert_eq!(
            json(Control::Ack { bytes: 4096 }),
            r#"{"t":"ack","bytes":4096}"#
        );
        assert_eq!(
            json(Control::Fail {
                reason: FailCode::BadChecksum
            }),
            r#"{"t":"fail","reason":"bad_checksum"}"#
        );
        assert_eq!(
            json(Control::OfferEnd { count: 1, total: 5 }),
            r#"{"t":"offer_end","count":1,"total":5}"#
        );
        let digest = "ab".repeat(32);
        assert_eq!(
            json(Control::OfferPart {
                v: 1,
                seq: 0,
                files: vec![entry(&["Photos", "a.jpg"], 5, 0xab)],
                z: Vec::new(),
            }),
            format!(
                r#"{{"t":"offer_part","v":1,"seq":0,"files":[{{"path":["Photos","a.jpg"],"size":5,"sha256":"{digest}"}}]}}"#
            )
        );
    }

    #[test]
    fn a_data_frame_carries_its_bytes_unchanged() {
        let bytes: Vec<u8> = (0..=255).collect();
        let encoded = Frame::Data(&bytes).encode().unwrap();
        assert_eq!(encoded[0], 0x02);
        assert_eq!(Frame::decode(&encoded).unwrap(), Frame::Data(&bytes));
    }

    #[test]
    fn the_largest_data_frame_fits_and_one_byte_more_does_not() {
        let most = vec![7u8; MAX_DATA_BYTES];
        let encoded = Frame::Data(&most).encode().unwrap();
        assert_eq!(encoded.len(), MAX_FRAME_BYTES);
        assert_eq!(Frame::decode(&encoded).unwrap(), Frame::Data(&most));

        let too_many = vec![7u8; MAX_DATA_BYTES + 1];
        assert_eq!(Frame::Data(&too_many).encode(), Err(FrameError::TooLong));
        let mut raw = vec![0x02];
        raw.extend_from_slice(&too_many);
        assert_eq!(Frame::decode(&raw), Err(FrameError::TooLong));
    }

    #[test]
    fn an_offer_part_too_big_for_one_frame_is_refused_when_written() {
        let files = (0..400)
            .map(|n| entry(&[&format!("file-{n}.bin")], 1, 1))
            .collect();
        let part = Control::OfferPart {
            v: FRAME_VERSION,
            seq: 0,
            files,
            z: Vec::new(),
        };
        assert_eq!(Frame::Control(part).encode(), Err(FrameError::TooLong));
    }

    #[test]
    fn frames_that_cannot_be_read_are_errors() {
        let cases: [(&[u8], FrameError); 12] = [
            (b"", FrameError::Empty),
            (b"\x00{}", FrameError::UnknownType),
            (b"\x03abc", FrameError::UnknownType),
            (b"\xffabc", FrameError::UnknownType),
            (b"\x02", FrameError::EmptyData),
            (b"\x01", FrameError::BadControl),
            (b"\x01not json", FrameError::BadControl),
            (b"\x01{}", FrameError::BadControl),
            (b"\x01{\"t\":\"reboot\"}", FrameError::BadControl),
            (b"\x01{\"t\":\"file_begin\"}", FrameError::BadControl),
            (
                b"\x01{\"t\":\"file_begin\",\"index\":-1}",
                FrameError::BadControl,
            ),
            (b"\x01\xff\xfe", FrameError::BadControl),
        ];
        for (raw, expected) in cases {
            assert_eq!(Frame::decode(raw), Err(expected), "{raw:?}");
        }
    }

    #[test]
    fn a_checksum_must_be_exactly_64_lowercase_hex_digits() {
        let part = |digest: &str| {
            format!(
                "\x01{{\"t\":\"offer_part\",\"v\":1,\"seq\":0,\"files\":[{{\"path\":[\"a\"],\"size\":1,\"sha256\":\"{digest}\"}}]}}"
            )
        };
        assert!(Frame::decode(part(&"0f".repeat(32)).as_bytes()).is_ok());
        for bad in [
            "0f".repeat(31),
            "0f".repeat(33),
            "0F".repeat(32),
            "zz".repeat(32),
            String::new(),
        ] {
            assert_eq!(
                Frame::decode(part(&bad).as_bytes()),
                Err(FrameError::BadControl),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_offer_in_another_format_version_is_refused() {
        let raw = b"\x01{\"t\":\"offer_part\",\"v\":2,\"seq\":0,\"files\":[]}";
        assert_eq!(Frame::decode(raw), Err(FrameError::Version));
    }

    /// The transfer is over whatever the reason, so a reason from a newer
    /// receiver is read, and the sender stops waiting.
    #[test]
    fn a_fail_reason_from_a_newer_receiver_is_still_read() {
        let raw = b"\x01{\"t\":\"fail\",\"reason\":\"quota\"}";
        assert_eq!(
            Frame::decode(raw).unwrap(),
            Frame::Control(Control::Fail {
                reason: FailCode::Other
            })
        );
    }

    #[test]
    fn nothing_from_the_sender_shows_in_debug_output() {
        let offer = Control::OfferPart {
            v: FRAME_VERSION,
            seq: 0,
            files: vec![entry(&["secret-plans.txt"], 5, 0xab)],
            z: Vec::new(),
        };
        let shown = format!(
            "{:?} {:?} {:?} {:?}",
            Frame::Control(offer.clone()),
            offer,
            entry(&["secret-plans.txt"], 5, 0xab),
            Frame::Data(b"secret bytes"),
        );
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("Data(12 bytes)"), "{shown}");
        assert!(shown.contains("offer_part"), "{shown}");
    }

    #[test]
    fn an_error_never_holds_part_of_the_frame() {
        let shown = format!(
            "{:?} {}",
            Frame::decode(b"\x01{\"t\":\"secret-name\"}").unwrap_err(),
            Frame::decode(b"\x01{\"t\":\"secret-name\"}").unwrap_err()
        );
        assert!(!shown.contains("secret"), "{shown}");
    }
}
