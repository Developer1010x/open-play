//! Notice Sync on the wire: the messages on the `notices` data channel (#198).
//!
//! The phone asks for [`Ability::Notices`](crate::Ability::Notices) on
//! signaling; after the grant it opens the `notices` channel and is the only
//! side that writes to it. One message per data channel message, big-endian:
//!
//! | kind | message |
//! |---|---|
//! | `0x01` | post: `posted_at_ms` `u64`, then five strings, each a `u16` byte length and UTF-8: id, app id, app label, title, body |
//! | `0x02` | withdraw: one string, the id |
//!
//! A message is at most [`MAX_NOTICE_MESSAGE_BYTES`]. A cleaned notice
//! ([`sanitize`](super::sanitize)) always fits, and the phone sends only
//! cleaned notices; the computer cleans each one again, so nothing depends on
//! the phone having done it ([`NoticeSync::handle`](super::NoticeSync::handle)).
//!
//! **The allow lists.** Each device keeps its own, and both start empty. The
//! phone sends nothing from an app the person did not allow on the phone; the
//! computer drops (and counts) a post from an app not allowed on the
//! computer. There is no message that reads or changes the other device's
//! list, so neither device can widen what the other shows.
//!
//! **Private notices.** The phone sends a `VISIBILITY_PRIVATE` notice only as
//! its public version, and nothing if it has none; a `VISIBILITY_SECRET` one
//! never. That is the phone's rule (`android/core-notices`, `NoticeSource`):
//! on the wire both look like any other post.
//!
//! Anything else (an unknown kind, a length that runs past the end or leaves
//! bytes over, text that is not UTF-8, a message over the limit, more than
//! [`MAX_NOTICE_MESSAGES_PER_WINDOW`] messages in a second) is not this
//! protocol: [`NoticeReader::read`] says so and the caller closes the channel.
//! A notice that is well formed but breaks a rule (too long, hidden
//! characters, unknown app) is the session's to drop; the channel stays.
//!
//! Nothing here logs, and no error holds any text.

use thiserror::Error;

use super::notice::{Notice, RawNotice};
use super::sync::NoticeMessage;
use crate::input::Millis;

/// The label of the data channel notices travel on: the wire name of the
/// Notices ability.
pub const NOTICES_CHANNEL_LABEL: &str = "notices";
/// The longest message. A cleaned notice is at most 856 characters of text,
/// so at most 3424 bytes of UTF-8 plus 19 bytes of framing.
pub const MAX_NOTICE_MESSAGE_BYTES: usize = 4096;
/// Messages accepted per [`NOTICE_WINDOW_MS`]. An honest phone sends at most
/// ten posts in ten seconds, but stopping an app withdraws everything of it
/// that is shown or queued (up to 84) at once.
pub const MAX_NOTICE_MESSAGES_PER_WINDOW: u32 = 128;
/// Length of the message-count window.
pub const NOTICE_WINDOW_MS: u64 = 1_000;

const POST: u8 = 0x01;
const WITHDRAW: u8 = 0x02;

/// Why a message is not this protocol. Close the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoticeWireError {
    #[error("the message is empty")]
    Empty,
    #[error("the message is over the limit")]
    TooLarge,
    #[error("the message kind is unknown")]
    UnknownKind,
    #[error("a length runs past the end of the message")]
    Truncated,
    #[error("bytes are left after the last field")]
    TrailingBytes,
    #[error("a text field is not UTF-8")]
    NotUtf8,
    #[error("too many messages")]
    TooMany,
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Option<()> {
    let len = u16::try_from(s.len()).ok()?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(s.as_bytes());
    Some(())
}

/// The post message for a cleaned notice, or `None` if it would not fit (a
/// field over `u16::MAX` bytes or a message over
/// [`MAX_NOTICE_MESSAGE_BYTES`]). Cleaning keeps every notice far below
/// that, so `None` means a bug upstream: send nothing rather than a broken
/// message.
pub fn encode_post(notice: &Notice) -> Option<Vec<u8>> {
    post_bytes(
        notice.posted_at_ms(),
        [
            notice.id(),
            notice.app_id(),
            notice.app_label(),
            notice.title(),
            notice.body(),
        ],
    )
}

fn post_bytes(posted_at_ms: u64, fields: [&str; 5]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(64);
    out.push(POST);
    out.extend_from_slice(&posted_at_ms.to_be_bytes());
    for s in fields {
        put_str(&mut out, s)?;
    }
    (out.len() <= MAX_NOTICE_MESSAGE_BYTES).then_some(out)
}

/// The withdraw message, or `None` for an id that would not fit.
pub fn encode_withdraw(id: &str) -> Option<Vec<u8>> {
    let mut out = vec![WITHDRAW];
    put_str(&mut out, id)?;
    (out.len() <= MAX_NOTICE_MESSAGE_BYTES).then_some(out)
}

struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], NoticeWireError> {
        if self.rest.len() < n {
            return Err(NoticeWireError::Truncated);
        }
        let (head, tail) = self.rest.split_at(n);
        self.rest = tail;
        Ok(head)
    }

    fn string(&mut self) -> Result<String, NoticeWireError> {
        let len = self.take(2)?;
        let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| NoticeWireError::NotUtf8)
    }

    fn end(&self) -> Result<(), NoticeWireError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(NoticeWireError::TrailingBytes)
        }
    }
}

/// The computer's end of one `notices` channel.
pub struct NoticeReader {
    window_start: Millis,
    count: u32,
}

impl std::fmt::Debug for NoticeReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NoticeReader { .. }")
    }
}

impl NoticeReader {
    /// Starts the rate window at `now`.
    pub fn new(now: Millis) -> Self {
        Self {
            window_start: now,
            count: 0,
        }
    }

    /// Reads one message, for `NoticeSync::handle`. An error means: close
    /// the channel.
    pub fn read(&mut self, message: &[u8], now: Millis) -> Result<NoticeMessage, NoticeWireError> {
        if now.since(self.window_start) >= NOTICE_WINDOW_MS {
            self.window_start = now;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        if self.count > MAX_NOTICE_MESSAGES_PER_WINDOW {
            return Err(NoticeWireError::TooMany);
        }
        let Some((&kind, body)) = message.split_first() else {
            return Err(NoticeWireError::Empty);
        };
        if message.len() > MAX_NOTICE_MESSAGE_BYTES {
            return Err(NoticeWireError::TooLarge);
        }
        let mut c = Cursor { rest: body };
        let read = match kind {
            POST => {
                let t = c.take(8)?;
                let posted_at_ms =
                    u64::from_be_bytes([t[0], t[1], t[2], t[3], t[4], t[5], t[6], t[7]]);
                NoticeMessage::Post(RawNotice {
                    id: c.string()?,
                    app_id: c.string()?,
                    app_label: c.string()?,
                    title: c.string()?,
                    body: c.string()?,
                    posted_at_ms,
                })
            }
            WITHDRAW => NoticeMessage::Withdraw { id: c.string()? },
            _ => return Err(NoticeWireError::UnknownKind),
        };
        c.end()?;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice_sync::{sanitize, MAX_BODY_CHARS, MAX_TITLE_CHARS};

    fn raw(title: &str, body: &str) -> RawNotice {
        RawNotice {
            id: "n1".into(),
            app_id: "com.example.chat".into(),
            app_label: "Chat".into(),
            title: title.into(),
            body: body.into(),
            posted_at_ms: 1_766_448_000_000,
        }
    }

    fn read_one(m: &[u8]) -> Result<NoticeMessage, NoticeWireError> {
        NoticeReader::new(Millis(0)).read(m, Millis(0))
    }

    #[test]
    fn the_wire_shape_is_fixed() {
        let n = sanitize(&RawNotice {
            id: "a".into(),
            app_id: "b".into(),
            app_label: "C".into(),
            title: "T".into(),
            body: "".into(),
            posted_at_ms: 258,
        })
        .unwrap();
        assert_eq!(
            encode_post(&n).unwrap(),
            [1, 0, 0, 0, 0, 0, 0, 1, 2, 0, 1, b'a', 0, 1, b'b', 0, 1, b'C', 0, 1, b'T', 0, 0]
        );
        assert_eq!(encode_withdraw("a").unwrap(), [2, 0, 1, b'a']);
    }

    #[test]
    fn a_cleaned_notice_survives_the_trip_and_the_largest_fits() {
        let n = sanitize(&raw("Hello", "first line\nsecond 🙂")).unwrap();
        let NoticeMessage::Post(back) = read_one(&encode_post(&n).unwrap()).unwrap() else {
            panic!("not a post");
        };
        assert_eq!(sanitize(&back), Ok(n));
        // Four-byte characters at every limit.
        let big = sanitize(&RawNotice {
            id: "i".repeat(64),
            app_id: "a".repeat(128),
            app_label: "😀".repeat(64),
            title: "😀".repeat(MAX_TITLE_CHARS * 3),
            body: "😀".repeat(MAX_BODY_CHARS * 3),
            posted_at_ms: u64::MAX,
        })
        .unwrap();
        let m = encode_post(&big).unwrap();
        assert!(m.len() <= MAX_NOTICE_MESSAGE_BYTES, "{}", m.len());
        assert!(read_one(&m).is_ok());
        assert_eq!(
            read_one(&encode_withdraw("n1").unwrap()),
            Ok(NoticeMessage::Withdraw { id: "n1".into() })
        );
    }

    /// Text that would spoof the screen is well formed on the wire; the
    /// session's sanitize strips it, so it never reaches the desktop.
    #[test]
    fn hidden_characters_pass_the_wire_and_are_cleaned_after_it() {
        let mut m = vec![POST];
        m.extend_from_slice(&0u64.to_be_bytes());
        for s in [
            "n1",
            "com.example.chat",
            "Ch\u{202e}at",
            "Bank\u{200b}",
            "x\u{0007}y",
        ] {
            put_str(&mut m, s).unwrap();
        }
        let NoticeMessage::Post(r) = read_one(&m).unwrap() else {
            panic!("not a post");
        };
        let n = sanitize(&r).unwrap();
        assert_eq!((n.app_label(), n.title(), n.body()), ("Chat", "Bank", "xy"));
    }

    #[test]
    fn hostile_messages_close_the_channel() {
        let good = encode_post(&sanitize(&raw("t", "b")).unwrap()).unwrap();
        let mut not_utf8 = vec![WITHDRAW, 0, 2, 0xc3, 0x28];
        let cases: Vec<(Vec<u8>, NoticeWireError)> = vec![
            (vec![], NoticeWireError::Empty),
            (vec![0x00], NoticeWireError::UnknownKind),
            (vec![0x03, 0, 0], NoticeWireError::UnknownKind),
            (good[..good.len() - 1].to_vec(), NoticeWireError::Truncated),
            (
                [good.clone(), vec![0]].concat(),
                NoticeWireError::TrailingBytes,
            ),
            (vec![POST, 0, 0, 0], NoticeWireError::Truncated),
            (vec![WITHDRAW], NoticeWireError::Truncated),
            (vec![WITHDRAW, 0xff, 0xff, b'a'], NoticeWireError::Truncated),
            (
                vec![WITHDRAW, 0, 1, b'a', b'b'],
                NoticeWireError::TrailingBytes,
            ),
            (std::mem::take(&mut not_utf8), NoticeWireError::NotUtf8),
            (
                vec![WITHDRAW, 0, 3, 0xed, 0xa0, 0x80],
                NoticeWireError::NotUtf8,
            ),
            (
                [vec![WITHDRAW, 0x10, 0x00], vec![b'a'; 4096]].concat(),
                NoticeWireError::TooLarge,
            ),
        ];
        for (m, e) in cases {
            assert_eq!(read_one(&m), Err(e), "{:?}", &m[..m.len().min(8)]);
        }
        assert_eq!(encode_withdraw(&"a".repeat(5000)), None);
    }

    #[test]
    fn a_flood_of_messages_closes_the_channel() {
        let w = encode_withdraw("x").unwrap();
        let mut r = NoticeReader::new(Millis(0));
        for _ in 0..MAX_NOTICE_MESSAGES_PER_WINDOW {
            assert!(r.read(&w, Millis(5)).is_ok());
        }
        assert_eq!(r.read(&w, Millis(6)), Err(NoticeWireError::TooMany));
        // The next window starts again.
        let mut r = NoticeReader::new(Millis(0));
        for n in 0..1000u64 {
            assert!(r.read(&w, Millis(n * 100)).is_ok());
        }
    }

    #[test]
    fn no_text_shows_in_debug_output() {
        let r = read_one(
            &encode_post(&sanitize(&raw("secret title", "secret body")).unwrap()).unwrap(),
        );
        let w = read_one(&encode_withdraw("secret id").unwrap());
        let shown = format!("{r:?} {w:?} {:?}", NoticeReader::new(Millis(0)));
        assert!(!shown.contains("secret"), "{shown}");
    }

    /// Nothing is sent rather than a message the reader would refuse.
    #[test]
    fn a_post_that_would_not_fit_is_not_written() {
        let field = "x".repeat(usize::from(u16::MAX) + 1);
        assert_eq!(post_bytes(1, ["i", "a", "A", &field, ""]), None);
        let big = "x".repeat(MAX_NOTICE_MESSAGE_BYTES);
        assert_eq!(post_bytes(1, ["i", "a", "A", "", &big]), None);
        let m = post_bytes(1, ["i", "a", "A", "t", "b"]).unwrap();
        assert!(read_one(&m).is_ok());
    }

    /// The format is frozen: an incompatible change is a new ability name
    /// (`docs/architecture.md`, "Ability data channels"), never a new kind.
    #[test]
    fn the_kinds_are_exactly_the_frozen_set() {
        for b in 0..=255u8 {
            let unknown = read_one(&[b]) == Err(NoticeWireError::UnknownKind);
            assert_eq!(
                unknown,
                ![POST, WITHDRAW].contains(&b),
                "kind {b:#04x}: kinds are frozen; a new format needs a new ability name"
            );
        }
    }
}
