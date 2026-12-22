//! Carrying copied text between two devices: the frames on the `clipboard`
//! data channel, and one end of that channel.
//!
//! [`SharedClipboard`] decides what may leave and what may be written here.
//! This file only moves text those decisions let through. One item on the
//! wire is:
//!
//! - one **start** frame: byte `0x01`, then JSON `{"t":"text","v":1,"bytes":N}`;
//! - then **data** frames: byte `0x02`, then up to 16383 bytes, until `N`
//!   bytes have come. There is no end frame: the count ends the item.
//!
//! An item is at most [`MAX_CLIPBOARD_BYTES`], so at most five frames. A
//! frame is one data channel message (16 KiB at most).
//!
//! A peer that sends anything else (an unknown frame, a size over the
//! limit, data with no start, a second start inside an item) is not
//! speaking this protocol: [`ClipboardLink::on_frame`] says so, and the
//! caller closes the channel.
//!
//! Nothing here logs. `Debug` never shows text.

use serde::{Deserialize, Serialize};

use super::{ClipboardItem, ClipboardMode, Refused, SharedClipboard, MAX_CLIPBOARD_BYTES};
use crate::input::Millis;
use crate::Abilities;

/// The label of the data channel copied text travels on: the wire name of
/// the Clipboard ability.
pub const CLIPBOARD_CHANNEL_LABEL: &str = "clipboard";

/// The largest frame: one data channel message.
const MAX_FRAME_BYTES: usize = 16 * 1024;
/// The most text bytes in one data frame.
const MAX_DATA_BYTES: usize = MAX_FRAME_BYTES - 1;
const START: u8 = 0x01;
const DATA: u8 = 0x02;
/// The version of this frame format.
const VERSION: u8 = 1;
/// The mime type every item on the wire has. Text only.
const TEXT_MIME: &str = "text/plain;charset=utf-8";

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", deny_unknown_fields)]
enum Start {
    Text { v: u8, bytes: usize },
}

/// What a frame from the peer led to.
#[derive(Clone, PartialEq, Eq)]
pub enum Arrived {
    /// Part of an item; nothing to do yet.
    Nothing,
    /// A whole item passed every check. Write it to the clipboard.
    Text(String),
    /// A whole item arrived and was not accepted (sharing is off here, the
    /// permission is gone, too many items...). It is dropped; the channel
    /// stays open.
    Refused(Refused),
    /// Not this protocol. Close the channel.
    CloseChannel,
}

// By hand: never the text.
impl std::fmt::Debug for Arrived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing => f.write_str("Nothing"),
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::Refused(why) => write!(f, "Refused({why:?})"),
            Self::CloseChannel => f.write_str("CloseChannel"),
        }
    }
}

/// An item that is arriving.
struct Partial {
    expected: usize,
    bytes: Vec<u8>,
}

/// One end of the `clipboard` channel with one device.
pub struct ClipboardLink {
    rules: SharedClipboard,
    device_id: String,
    partial: Option<Partial>,
}

impl std::fmt::Debug for ClipboardLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardLink")
            .field("mode", &self.rules.mode())
            .field("arriving", &self.partial.is_some())
            .finish()
    }
}

impl ClipboardLink {
    /// A link with `device_id`, the name its Clipboard grant is kept under.
    /// It starts in `mode`; [`ClipboardMode::Off`] sends and accepts nothing.
    pub fn new(device_id: &str, mode: ClipboardMode) -> Self {
        let mut rules = SharedClipboard::new();
        rules.set_mode(mode);
        Self {
            rules,
            device_id: device_id.to_string(),
            partial: None,
        }
    }

    pub fn mode(&self) -> ClipboardMode {
        self.rules.mode()
    }

    pub fn set_mode(&mut self, mode: ClipboardMode) {
        self.rules.set_mode(mode);
    }

    /// The local clipboard changed. In [`ClipboardMode::Auto`] this gives the
    /// frames to send, if the text may leave.
    pub fn local_copy(
        &mut self,
        abilities: &Abilities,
        item: &ClipboardItem,
        now: Millis,
    ) -> Result<Vec<Vec<u8>>, Refused> {
        let text = self
            .rules
            .on_local_copy(abilities, &self.device_id, item, now)?;
        Ok(frames_for(text.as_str()))
    }

    /// The person pressed "send clipboard". Gives the frames to send, if the
    /// text may leave. A secret is still refused.
    pub fn send_now(
        &mut self,
        abilities: &Abilities,
        item: &ClipboardItem,
        now: Millis,
    ) -> Result<Vec<Vec<u8>>, Refused> {
        let text = self.rules.send_now(abilities, &self.device_id, item, now)?;
        Ok(frames_for(text.as_str()))
    }

    /// One message arrived on the channel.
    pub fn on_frame(&mut self, abilities: &Abilities, frame: &[u8], now: Millis) -> Arrived {
        let Some((&kind, body)) = frame.split_first() else {
            return self.broken();
        };
        if frame.len() > MAX_FRAME_BYTES {
            return self.broken();
        }
        match kind {
            START => {
                // A start inside an item, or one that cannot be read.
                let Ok(Start::Text { v, bytes }) = serde_json::from_slice::<Start>(body) else {
                    return self.broken();
                };
                if self.partial.is_some()
                    || v != VERSION
                    || bytes == 0
                    || bytes > MAX_CLIPBOARD_BYTES
                {
                    return self.broken();
                }
                self.partial = Some(Partial {
                    expected: bytes,
                    bytes: Vec::with_capacity(bytes),
                });
                Arrived::Nothing
            }
            DATA => {
                let Some(partial) = &mut self.partial else {
                    return self.broken();
                };
                // Never more than was announced, and never an empty frame.
                if body.is_empty() || partial.bytes.len() + body.len() > partial.expected {
                    return self.broken();
                }
                partial.bytes.extend_from_slice(body);
                if partial.bytes.len() < partial.expected {
                    return Arrived::Nothing;
                }
                let whole = self.partial.take().map(|p| p.bytes).unwrap_or_default();
                match self
                    .rules
                    .on_received(abilities, &self.device_id, TEXT_MIME, &whole, now)
                {
                    Ok(text) => Arrived::Text(text),
                    Err(why) => Arrived::Refused(why),
                }
            }
            _ => self.broken(),
        }
    }

    /// The channel or the session is gone: drop a half item and forget what
    /// was seen. The mode stays.
    pub fn end_session(&mut self) {
        self.partial = None;
        self.rules.end_session();
    }

    fn broken(&mut self) -> Arrived {
        self.partial = None;
        Arrived::CloseChannel
    }
}

/// One item as frames: the start, then the text in pieces.
fn frames_for(text: &str) -> Vec<Vec<u8>> {
    let bytes = text.as_bytes();
    let start = Start::Text {
        v: VERSION,
        bytes: bytes.len(),
    };
    let mut first = vec![START];
    // A tag and two small numbers: serialising cannot fail.
    first.extend(serde_json::to_vec(&start).unwrap_or_default());
    let mut frames = vec![first];
    for piece in bytes.chunks(MAX_DATA_BYTES) {
        let mut frame = Vec::with_capacity(piece.len() + 1);
        frame.push(DATA);
        frame.extend_from_slice(piece);
        frames.push(frame);
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{request_clipboard, SourceHints, RATE_MAX_ITEMS};
    use crate::{Ability, Outcome};
    use openplay_crypto::pairing::PairedStore;

    const DEVICE: &str = "dev";

    fn abilities(granted: bool) -> Abilities {
        let mut abilities = Abilities::new(PairedStore::new(std::path::PathBuf::from(
            "/nonexistent/p.json",
        )));
        if granted {
            let id = request_clipboard(&mut abilities, DEVICE, "Laptop")
                .unwrap()
                .id();
            assert!(matches!(abilities.decide(id, true), Outcome::Granted(_)));
            assert!(abilities.is_granted(DEVICE, Ability::Clipboard));
        }
        abilities
    }

    fn link(mode: ClipboardMode) -> ClipboardLink {
        ClipboardLink::new(DEVICE, mode)
    }

    /// Feeds every frame and returns what the last one led to.
    fn deliver(
        to: &mut ClipboardLink,
        grants: &Abilities,
        frames: &[Vec<u8>],
        now: Millis,
    ) -> Arrived {
        let mut last = Arrived::Nothing;
        for (n, frame) in frames.iter().enumerate() {
            last = to.on_frame(grants, frame, now);
            if n + 1 < frames.len() {
                assert_eq!(last, Arrived::Nothing, "frame {n}");
            }
        }
        last
    }

    #[test]
    fn text_sent_on_request_arrives_whole_whatever_its_size() {
        let grants = abilities(true);
        let big = "é".repeat(MAX_CLIPBOARD_BYTES / 2);
        let edge = "x".repeat(MAX_DATA_BYTES);
        let over_edge = "y".repeat(MAX_DATA_BYTES + 1);
        for (n, text) in ["hello", "ünï¢ødé 🙂\nsecond line", &edge, &over_edge, &big]
            .into_iter()
            .enumerate()
        {
            let mut here = link(ClipboardMode::OnDemand);
            let mut there = link(ClipboardMode::OnDemand);
            let now = Millis(n as u64 * 100_000);
            let frames = here
                .send_now(&grants, &ClipboardItem::text(text), now)
                .unwrap();
            assert!(frames.len() <= 6);
            assert!(frames.iter().all(|f| f.len() <= MAX_FRAME_BYTES));
            assert_eq!(
                deliver(&mut there, &grants, &frames, now),
                Arrived::Text(text.to_string())
            );
        }
    }

    /// The start frame's shape is fixed here, so a change is a decision.
    #[test]
    fn the_wire_shape_is_fixed() {
        let frames = frames_for("hi");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0][0], 0x01);
        assert_eq!(&frames[0][1..], br#"{"t":"text","v":1,"bytes":2}"#);
        assert_eq!(frames[1], [0x02, b'h', b'i']);
    }

    #[test]
    fn nothing_is_sent_while_off_on_demand_needs_the_button_and_auto_sends_a_copy() {
        let grants = abilities(true);
        let item = ClipboardItem::text("copied");

        let mut off = link(ClipboardMode::Off);
        assert_eq!(off.local_copy(&grants, &item, Millis(0)), Err(Refused::Off));
        assert_eq!(off.send_now(&grants, &item, Millis(0)), Err(Refused::Off));

        let mut on_demand = link(ClipboardMode::OnDemand);
        assert_eq!(
            on_demand.local_copy(&grants, &item, Millis(0)),
            Err(Refused::WaitingForRequest)
        );
        assert!(on_demand.send_now(&grants, &item, Millis(0)).is_ok());

        let mut auto = link(ClipboardMode::Auto);
        assert!(auto.local_copy(&grants, &item, Millis(0)).is_ok());
    }

    #[test]
    fn without_the_permission_nothing_leaves_and_nothing_is_accepted() {
        let granted = abilities(true);
        let none = abilities(false);
        let item = ClipboardItem::text("copied");

        let mut here = link(ClipboardMode::Auto);
        assert_eq!(
            here.send_now(&none, &item, Millis(0)),
            Err(Refused::NotAllowed)
        );
        assert_eq!(
            here.local_copy(&none, &item, Millis(0)),
            Err(Refused::NotAllowed)
        );

        // Text that arrives anyway is read off the channel and dropped.
        let frames = link(ClipboardMode::Auto)
            .send_now(&granted, &item, Millis(0))
            .unwrap();
        assert_eq!(
            deliver(&mut here, &none, &frames, Millis(0)),
            Arrived::Refused(Refused::NotAllowed)
        );
        let mut off = link(ClipboardMode::Off);
        assert_eq!(
            deliver(&mut off, &granted, &frames, Millis(0)),
            Arrived::Refused(Refused::Off)
        );
    }

    /// The rule the issue names: a password-manager copy is never sent, not
    /// even when the person presses "send clipboard".
    #[test]
    fn a_password_manager_copy_is_never_sent() {
        let grants = abilities(true);
        let marks = [
            SourceHints {
                kde_password_manager_secret: true,
                ..SourceHints::default()
            },
            SourceHints {
                concealed: true,
                ..SourceHints::default()
            },
            SourceHints {
                exclude_from_history: true,
                ..SourceHints::default()
            },
        ];
        for hints in marks {
            let secret = ClipboardItem {
                hints,
                ..ClipboardItem::text("hunter2")
            };
            for mode in [ClipboardMode::Auto, ClipboardMode::OnDemand] {
                let mut here = link(mode);
                assert_eq!(
                    here.send_now(&grants, &secret, Millis(0)),
                    Err(Refused::Sensitive)
                );
                assert!(
                    here.local_copy(&grants, &secret, Millis(0)).is_err(),
                    "{hints:?}"
                );
            }
        }
    }

    /// Text that came from the other device is not sent straight back, so
    /// two devices in Auto do not pass one copy back and forth for ever.
    #[test]
    fn text_that_arrived_is_not_sent_back() {
        let grants = abilities(true);
        let mut here = link(ClipboardMode::Auto);
        let mut there = link(ClipboardMode::Auto);
        let frames = here
            .local_copy(&grants, &ClipboardItem::text("ping"), Millis(0))
            .unwrap();
        let Arrived::Text(text) = deliver(&mut there, &grants, &frames, Millis(0)) else {
            panic!("expected the text");
        };
        // Writing it to the clipboard there raises "the clipboard changed".
        assert_eq!(
            there.local_copy(&grants, &ClipboardItem::text(&text), Millis(1)),
            Err(Refused::Echo)
        );
        // Something else copied there does go out.
        assert!(there
            .local_copy(&grants, &ClipboardItem::text("pong"), Millis(2))
            .is_ok());
    }

    #[test]
    fn too_many_items_in_a_short_time_are_refused_and_the_channel_stays() {
        let grants = abilities(true);
        let mut sender = link(ClipboardMode::Auto);
        let mut receiver = link(ClipboardMode::Auto);
        for n in 0..RATE_MAX_ITEMS {
            let text = format!("item {n}");
            let frames = frames_for(&text);
            assert_eq!(
                deliver(&mut receiver, &grants, &frames, Millis(n as u64)),
                Arrived::Text(text)
            );
        }
        // One more inside the window: dropped, not a protocol error.
        assert_eq!(
            deliver(
                &mut receiver,
                &grants,
                &frames_for("one too many"),
                Millis(10)
            ),
            Arrived::Refused(Refused::RateLimited)
        );
        // The sending side has its own limit.
        for n in 0..RATE_MAX_ITEMS {
            let item = ClipboardItem::text(&format!("out {n}"));
            assert!(sender.send_now(&grants, &item, Millis(n as u64)).is_ok());
        }
        assert_eq!(
            sender.send_now(&grants, &ClipboardItem::text("again"), Millis(10)),
            Err(Refused::RateLimited)
        );
    }

    #[test]
    fn anything_that_is_not_the_protocol_closes_the_channel() {
        let grants = abilities(true);
        let start = |json: &str| {
            let mut frame = vec![START];
            frame.extend_from_slice(json.as_bytes());
            frame
        };
        let over = format!(
            r#"{{"t":"text","v":1,"bytes":{}}}"#,
            MAX_CLIPBOARD_BYTES + 1
        );
        let alone: Vec<Vec<u8>> = vec![
            vec![],
            vec![0x09, 1, 2],
            vec![DATA, b'x'],
            vec![START],
            start("not json"),
            start(r#"{"t":"image","v":1,"bytes":4}"#),
            start(r#"{"t":"text","v":2,"bytes":4}"#),
            start(r#"{"t":"text","v":1,"bytes":0}"#),
            start(r#"{"t":"text","v":1,"bytes":4,"run":"x"}"#),
            start(r#"{"t":"text","v":1,"bytes":-1}"#),
            start(&over),
            vec![DATA; MAX_FRAME_BYTES + 1],
        ];
        for frame in alone {
            let mut receiver = link(ClipboardMode::Auto);
            assert_eq!(
                receiver.on_frame(&grants, &frame, Millis(0)),
                Arrived::CloseChannel,
                "{:?}",
                &frame[..frame.len().min(16)]
            );
        }

        // Inside an item: more bytes than announced, an empty data frame, a
        // second start.
        for bad in [
            vec![DATA, b'a', b'b', b'c'],
            vec![DATA],
            start(r#"{"t":"text","v":1,"bytes":2}"#),
        ] {
            let mut receiver = link(ClipboardMode::Auto);
            let begun = receiver.on_frame(
                &grants,
                &start(r#"{"t":"text","v":1,"bytes":2}"#),
                Millis(0),
            );
            assert_eq!(begun, Arrived::Nothing);
            assert_eq!(
                receiver.on_frame(&grants, &bad, Millis(0)),
                Arrived::CloseChannel
            );
            // The half item is gone: data after it has no start.
            assert_eq!(
                receiver.on_frame(&grants, &[DATA, b'a'], Millis(0)),
                Arrived::CloseChannel
            );
        }
    }

    /// Bytes that are not UTF-8 are refused whole, never repaired.
    #[test]
    fn text_that_is_not_utf8_is_refused_not_repaired() {
        let grants = abilities(true);
        let mut receiver = link(ClipboardMode::Auto);
        let mut start = vec![START];
        start.extend_from_slice(br#"{"t":"text","v":1,"bytes":2}"#);
        let begun = receiver.on_frame(&grants, &start, Millis(0));
        assert_eq!(begun, Arrived::Nothing);
        assert_eq!(
            receiver.on_frame(&grants, &[DATA, 0xff, 0xfe], Millis(0)),
            Arrived::Refused(Refused::NotUtf8)
        );
    }

    #[test]
    fn the_end_of_a_session_drops_a_half_item() {
        let grants = abilities(true);
        let mut receiver = link(ClipboardMode::Auto);
        let frames = frames_for(&"z".repeat(MAX_DATA_BYTES + 10));
        assert_eq!(
            receiver.on_frame(&grants, &frames[0], Millis(0)),
            Arrived::Nothing
        );
        assert_eq!(
            receiver.on_frame(&grants, &frames[1], Millis(0)),
            Arrived::Nothing
        );
        receiver.end_session();
        // The rest of the old item has no start any more.
        assert_eq!(
            receiver.on_frame(&grants, &frames[2], Millis(0)),
            Arrived::CloseChannel
        );
        assert_eq!(receiver.mode(), ClipboardMode::Auto, "the mode stays");
    }

    #[test]
    fn no_text_shows_in_debug_output() {
        let mut here = link(ClipboardMode::Auto);
        let frames = frames_for("top secret text");
        let grants = abilities(true);
        here.on_frame(&grants, &frames[0], Millis(0));
        let arrived = Arrived::Text("top secret text".to_string());
        let shown = format!("{here:?} {arrived:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
