//! Shared Clipboard: the decisions, and nothing else.
//!
//! First slice of card #97. This file decides whether a piece of copied text
//! may leave this device, and whether text that arrived may be written to the
//! clipboard. It reads no clipboard, opens no connection, shows no UI and
//! changes no wire message; the platform layer fills in [`ClipboardItem`] and
//! the transport (data channel, card #93) carries [`OutgoingText`].
//!
//! Rules, each with a test:
//!
//! - **Off by default.** [`ClipboardMode::Off`] sends and accepts nothing.
//! - **Consent first.** Every call needs a grant for [`Ability::Clipboard`]
//!   from [`Abilities`]. That ability is per session only, never "always"
//!   ([`request_clipboard`] always asks for [`Scope::Session`]).
//! - **Text only.** Other types are refused, not converted. Text over
//!   [`MAX_CLIPBOARD_BYTES`], that is not valid UTF-8 or that has control
//!   characters (other than tab, line feed and carriage return) is refused,
//!   never cut short, never repaired.
//! - **Secrets stay put.** A copy marked concealed by a password manager is
//!   never sent, even when the person presses "send clipboard".
//! - **No echo.** A copy that is sent by itself ([`ClipboardMode::Auto`]) is
//!   not sent if it just crossed. A person pressing "send clipboard" may send
//!   the same text again: the other clipboard may have changed since.
//! - **Rate limit** on both directions, on a clock the caller owns.
//! - **No content in logs.** `Debug` for text shows its length only.
//!
//! Nothing in this file logs or serialises clipboard text. [`ClipboardLink`]
//! (`clipboard/link.rs`) puts text these rules let through on the `clipboard`
//! data channel, and takes it off at the other end.

use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{Hash, Hasher};

use crate::input::Millis;
use crate::{Abilities, Ability, ConsentPrompt, RequestError, Scope};

mod link;

pub use link::{Arrived, ClipboardLink, CLIPBOARD_CHANNEL_LABEL};

/// Largest text, in bytes, that is sent or accepted.
pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;
/// How many recent item hashes are remembered for loop prevention.
pub const ECHO_MEMORY: usize = 8;
/// Items let through per [`RATE_WINDOW_MS`], per direction.
pub const RATE_MAX_ITEMS: usize = 5;
/// Length of the rate-limit window.
pub const RATE_WINDOW_MS: u64 = 10_000;

/// When copied text is sent. The default is [`Off`](Self::Off).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClipboardMode {
    /// Nothing is sent or accepted.
    #[default]
    Off,
    /// Every copy is sent as it happens (KDE, both ways).
    Auto,
    /// A copy is sent only when the person presses "send clipboard"
    /// (GNOME on Wayland, where the clipboard cannot be watched).
    OnDemand,
}

/// What the source said about the copy. The platform layer fills this in from
/// the clipboard's MIME types; this crate only decides from it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceHints {
    /// `x-kde-passwordManagerHint` was `secret` (KDE Klipper convention,
    /// used by KeePassXC, Bitwarden and others).
    pub kde_password_manager_secret: bool,
    /// Another "concealed" marker: `org.nspasteboard.ConcealedType` (macOS
    /// convention), `ExcludeClipboardContentFromMonitorProcessing` (Windows).
    /// What GNOME sets, if anything, is UNKNOWN; the platform layer maps it
    /// here when it is known.
    pub concealed: bool,
    /// The source asked that history and sync tools skip it
    /// (`org.nspasteboard.TransientType`, "exclude from history").
    pub exclude_from_history: bool,
}

impl SourceHints {
    /// Read the hints from `(mime type, data)` pairs of one clipboard offer.
    pub fn from_mime_entries<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Self {
        let mut hints = Self::default();
        for (mime, data) in entries {
            match mime {
                "x-kde-passwordManagerHint" => {
                    if data.trim_ascii() == b"secret" {
                        hints.kde_password_manager_secret = true;
                    }
                }
                "org.nspasteboard.ConcealedType"
                | "ExcludeClipboardContentFromMonitorProcessing" => hints.concealed = true,
                "org.nspasteboard.TransientType" => hints.exclude_from_history = true,
                _ => {}
            }
        }
        hints
    }

    /// Whether any marker says "do not share this".
    pub fn is_sensitive(&self) -> bool {
        self.kde_password_manager_secret || self.concealed || self.exclude_from_history
    }
}

/// One thing on the local clipboard, as the platform layer read it.
#[derive(Clone, PartialEq, Eq)]
pub struct ClipboardItem {
    /// MIME type of `bytes`, e.g. `text/plain;charset=utf-8`.
    pub mime: String,
    pub bytes: Vec<u8>,
    pub hints: SourceHints,
}

impl ClipboardItem {
    /// Plain UTF-8 text with no hints.
    pub fn text(text: &str) -> Self {
        Self {
            mime: "text/plain;charset=utf-8".to_string(),
            bytes: text.as_bytes().to_vec(),
            hints: SourceHints::default(),
        }
    }
}

impl fmt::Debug for ClipboardItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClipboardItem")
            .field("mime", &self.mime)
            .field("len", &self.bytes.len())
            .field("hints", &self.hints)
            .finish()
    }
}

/// Text that passed every check. Its `Debug` shows the length only.
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingText(String);

impl OutgoingText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn into_string(self) -> String {
        self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for OutgoingText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OutgoingText(len: {})", self.0.len())
    }
}

/// Why an item was not sent or not accepted. Never carries the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Mode is [`ClipboardMode::Off`].
    Off,
    /// [`ClipboardMode::OnDemand`] and the person has not pressed send.
    WaitingForRequest,
    /// No grant for [`Ability::Clipboard`] for this device.
    NotAllowed,
    /// The source marked it as a secret.
    Sensitive,
    /// Not plain text.
    NotText,
    /// Empty text.
    Empty,
    /// Over [`MAX_CLIPBOARD_BYTES`].
    TooLarge,
    /// Not valid UTF-8.
    NotUtf8,
    /// Has a control character other than tab, line feed, carriage return.
    ControlCharacters,
    /// An automatic copy with the content of a recent item, in either
    /// direction.
    Echo,
    /// Too many items in the window.
    RateLimited,
}

/// A fixed-size window of recent timestamps. Pick Up uses it too.
#[derive(Debug, Default)]
pub(crate) struct RateLimit {
    times: VecDeque<Millis>,
}

impl RateLimit {
    pub(crate) fn allow(&mut self, now: Millis) -> bool {
        while self
            .times
            .front()
            .is_some_and(|t| now.since(*t) >= RATE_WINDOW_MS)
        {
            self.times.pop_front();
        }
        if self.times.len() >= RATE_MAX_ITEMS {
            return false;
        }
        self.times.push_back(now);
        true
    }
}

/// The state of Shared Clipboard for one session with one device.
#[derive(Debug, Default)]
pub struct SharedClipboard {
    mode: ClipboardMode,
    /// Hashes only, never text; at most [`ECHO_MEMORY`].
    recent: VecDeque<u64>,
    out_rate: RateLimit,
    in_rate: RateLimit,
}

impl SharedClipboard {
    /// Off.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mode(&self) -> ClipboardMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: ClipboardMode) {
        self.mode = mode;
    }

    /// The local clipboard changed. In [`ClipboardMode::Auto`] the text comes
    /// back if it may be sent; in `OnDemand` this never sends.
    pub fn on_local_copy(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        item: &ClipboardItem,
        now: Millis,
    ) -> Result<OutgoingText, Refused> {
        match self.mode {
            ClipboardMode::Off => return Err(Refused::Off),
            ClipboardMode::OnDemand => return Err(Refused::WaitingForRequest),
            ClipboardMode::Auto => {}
        }
        self.send(abilities, device_id, item, now, false)
    }

    /// The person pressed "send clipboard". Works in `Auto` and `OnDemand`,
    /// not `Off`. A secret is still refused. A press is not a loop, so text
    /// that crossed before may be sent again; the rate limit still applies.
    pub fn send_now(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        item: &ClipboardItem,
        now: Millis,
    ) -> Result<OutgoingText, Refused> {
        if self.mode == ClipboardMode::Off {
            return Err(Refused::Off);
        }
        self.send(abilities, device_id, item, now, true)
    }

    /// Text arrived from the peer. On success the caller writes the returned
    /// text to the clipboard; the same text will not be sent back.
    pub fn on_received(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        mime: &str,
        bytes: &[u8],
        now: Millis,
    ) -> Result<String, Refused> {
        if self.mode == ClipboardMode::Off {
            return Err(Refused::Off);
        }
        if !abilities.is_granted(device_id, Ability::Clipboard) {
            return Err(Refused::NotAllowed);
        }
        let text = check_text(mime, bytes)?;
        if !self.in_rate.allow(now) {
            return Err(Refused::RateLimited);
        }
        self.remember(hash_of(text.as_bytes()));
        Ok(text)
    }

    /// The session ended: forget what was seen. The mode stays.
    pub fn end_session(&mut self) {
        self.recent.clear();
        self.out_rate = RateLimit::default();
        self.in_rate = RateLimit::default();
    }

    fn send(
        &mut self,
        abilities: &Abilities,
        device_id: &str,
        item: &ClipboardItem,
        now: Millis,
        pressed: bool,
    ) -> Result<OutgoingText, Refused> {
        if !abilities.is_granted(device_id, Ability::Clipboard) {
            return Err(Refused::NotAllowed);
        }
        if item.hints.is_sensitive() {
            return Err(Refused::Sensitive);
        }
        let text = check_text(&item.mime, &item.bytes)?;
        let hash = hash_of(text.as_bytes());
        if !pressed && self.recent.contains(&hash) {
            return Err(Refused::Echo);
        }
        if !self.out_rate.allow(now) {
            return Err(Refused::RateLimited);
        }
        self.remember(hash);
        Ok(OutgoingText(text))
    }

    fn remember(&mut self, hash: u64) {
        if self.recent.len() >= ECHO_MEMORY {
            self.recent.pop_front();
        }
        self.recent.push_back(hash);
    }
}

/// Ask a device's permission to share the clipboard. Always for this session
/// only: [`Ability::Clipboard`] never allows "always". One prompt at a time;
/// a second request while one is open gets [`RequestError::Busy`]. Nothing is
/// granted until a person answers, and no timer answers for them.
pub fn request_clipboard<'a>(
    abilities: &'a mut Abilities,
    device_id: &str,
    display_name: &str,
) -> Result<&'a ConsentPrompt, RequestError> {
    abilities.request(device_id, display_name, Ability::Clipboard, Scope::Session)
}

fn check_text(mime: &str, bytes: &[u8]) -> Result<String, Refused> {
    if !is_text_mime(mime) {
        return Err(Refused::NotText);
    }
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        return Err(Refused::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Refused::NotUtf8)?;
    if text.is_empty() {
        return Err(Refused::Empty);
    }
    // C0, DEL and C1: an escape sequence pasted into a terminal can act.
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(Refused::ControlCharacters);
    }
    Ok(text.to_string())
}

fn is_text_mime(mime: &str) -> bool {
    let lower = mime.trim().to_ascii_lowercase();
    if lower == "utf8_string" {
        return true;
    }
    let mut parts = lower.split(';').map(str::trim);
    if parts.next() != Some("text/plain") {
        return false;
    }
    // Only UTF-8 is understood; another charset is refused, not converted.
    parts.all(|p| match p.strip_prefix("charset=") {
        Some(cs) => matches!(cs.trim_matches('"'), "utf-8" | "utf8"),
        None => true,
    })
}

fn hash_of(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.len().hash(&mut h);
    bytes.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplay_crypto::pairing::PairedStore;

    const DEV: &str = "dev-1";

    /// A store whose file does not exist: nobody is remembered.
    fn store() -> PairedStore {
        PairedStore::new(std::path::PathBuf::from(
            "/nonexistent/openplay-clipboard-test.json",
        ))
    }

    fn granted() -> Abilities {
        let mut ab = Abilities::new(store());
        let id = request_clipboard(&mut ab, DEV, "Laptop").unwrap().id();
        ab.decide(id, true);
        ab
    }

    fn auto() -> SharedClipboard {
        let mut c = SharedClipboard::new();
        c.set_mode(ClipboardMode::Auto);
        c
    }

    #[test]
    fn off_by_default_sends_and_accepts_nothing() {
        let ab = granted();
        let mut c = SharedClipboard::new();
        assert_eq!(c.mode(), ClipboardMode::Off);
        let item = ClipboardItem::text("hello");
        assert_eq!(
            c.on_local_copy(&ab, DEV, &item, Millis(0)),
            Err(Refused::Off)
        );
        assert_eq!(c.send_now(&ab, DEV, &item, Millis(0)), Err(Refused::Off));
        assert_eq!(
            c.on_received(&ab, DEV, "text/plain", b"x", Millis(0)),
            Err(Refused::Off)
        );
    }

    #[test]
    fn on_demand_sends_nothing_until_asked() {
        let ab = granted();
        let mut c = SharedClipboard::new();
        c.set_mode(ClipboardMode::OnDemand);
        let item = ClipboardItem::text("hello");
        assert_eq!(
            c.on_local_copy(&ab, DEV, &item, Millis(0)),
            Err(Refused::WaitingForRequest)
        );
        let out = c.send_now(&ab, DEV, &item, Millis(1)).unwrap();
        assert_eq!(out.as_str(), "hello");
    }

    #[test]
    fn auto_sends_after_allow() {
        let ab = granted();
        let out = auto()
            .on_local_copy(&ab, DEV, &ClipboardItem::text("hi"), Millis(0))
            .unwrap();
        assert_eq!(out.into_string(), "hi");
    }

    #[test]
    fn nothing_without_a_grant() {
        let ab = Abilities::new(store());
        let mut c = auto();
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text("hi"), Millis(0)),
            Err(Refused::NotAllowed)
        );
        assert_eq!(
            c.on_received(&ab, DEV, "text/plain", b"hi", Millis(0)),
            Err(Refused::NotAllowed)
        );
    }

    #[test]
    fn grant_gone_after_end_session() {
        let mut ab = granted();
        ab.end_session(DEV);
        assert_eq!(
            auto().on_local_copy(&ab, DEV, &ClipboardItem::text("hi"), Millis(0)),
            Err(Refused::NotAllowed)
        );
    }

    #[test]
    fn password_manager_copy_is_not_sent() {
        let ab = granted();
        let hints = SourceHints::from_mime_entries([
            ("text/plain", b"hunter2".as_slice()),
            ("x-kde-passwordManagerHint", b"secret".as_slice()),
        ]);
        assert!(hints.kde_password_manager_secret);
        let item = ClipboardItem {
            hints,
            ..ClipboardItem::text("hunter2")
        };
        let mut c = auto();
        assert_eq!(
            c.on_local_copy(&ab, DEV, &item, Millis(0)),
            Err(Refused::Sensitive)
        );
        // Pressing send does not override it.
        c.set_mode(ClipboardMode::OnDemand);
        assert_eq!(
            c.send_now(&ab, DEV, &item, Millis(1)),
            Err(Refused::Sensitive)
        );
    }

    #[test]
    fn other_concealed_markers_are_sensitive() {
        for mime in [
            "org.nspasteboard.ConcealedType",
            "ExcludeClipboardContentFromMonitorProcessing",
            "org.nspasteboard.TransientType",
        ] {
            let hints = SourceHints::from_mime_entries([(mime, b"".as_slice())]);
            assert!(hints.is_sensitive(), "{mime}");
        }
        // The KDE hint with another value is not a secret marker.
        let hints =
            SourceHints::from_mime_entries([("x-kde-passwordManagerHint", b"other".as_slice())]);
        assert!(!hints.is_sensitive());
        assert!(!SourceHints::default().is_sensitive());
    }

    #[test]
    fn echo_is_not_sent_back() {
        let ab = granted();
        let mut c = auto();
        let got = c
            .on_received(
                &ab,
                DEV,
                "text/plain;charset=utf-8",
                b"from peer",
                Millis(0),
            )
            .unwrap();
        assert_eq!(got, "from peer");
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text("from peer"), Millis(1)),
            Err(Refused::Echo)
        );
        // New text is still sent.
        assert!(c
            .on_local_copy(&ab, DEV, &ClipboardItem::text("mine"), Millis(2))
            .is_ok());
        // And what was just sent is not sent twice.
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text("mine"), Millis(3)),
            Err(Refused::Echo)
        );
    }

    #[test]
    fn echo_memory_is_bounded() {
        let ab = granted();
        let mut c = auto();
        let mut now = 0;
        for i in 0..(ECHO_MEMORY + 3) {
            now += RATE_WINDOW_MS; // stay under the rate limit
            c.on_local_copy(
                &ab,
                DEV,
                &ClipboardItem::text(&format!("t{i}")),
                Millis(now),
            )
            .unwrap();
        }
        assert_eq!(c.recent.len(), ECHO_MEMORY);
        // The oldest was forgotten, so it may be sent again.
        now += RATE_WINDOW_MS;
        assert!(c
            .on_local_copy(&ab, DEV, &ClipboardItem::text("t0"), Millis(now))
            .is_ok());
    }

    #[test]
    fn oversize_refused_and_exact_limit_accepted() {
        let ab = granted();
        let mut c = auto();
        let big = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text(&big), Millis(0)),
            Err(Refused::TooLarge)
        );
        assert_eq!(
            c.on_received(&ab, DEV, "text/plain", big.as_bytes(), Millis(0)),
            Err(Refused::TooLarge)
        );
        let max = "a".repeat(MAX_CLIPBOARD_BYTES);
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text(&max), Millis(0))
                .unwrap()
                .len(),
            MAX_CLIPBOARD_BYTES
        );
    }

    #[test]
    fn non_text_and_bad_utf8_are_refused() {
        let ab = granted();
        let mut c = auto();
        let png = ClipboardItem {
            mime: "image/png".into(),
            bytes: vec![0x89, b'P'],
            hints: SourceHints::default(),
        };
        assert_eq!(
            c.on_local_copy(&ab, DEV, &png, Millis(0)),
            Err(Refused::NotText)
        );
        let latin1 = ClipboardItem {
            mime: "text/plain;charset=iso-8859-1".into(),
            bytes: b"abc".to_vec(),
            hints: SourceHints::default(),
        };
        assert_eq!(
            c.on_local_copy(&ab, DEV, &latin1, Millis(0)),
            Err(Refused::NotText)
        );
        let bad = ClipboardItem {
            bytes: vec![0xff, 0xfe, b'a'],
            ..ClipboardItem::text("")
        };
        assert_eq!(
            c.on_local_copy(&ab, DEV, &bad, Millis(0)),
            Err(Refused::NotUtf8)
        );
        assert_eq!(
            c.on_received(&ab, DEV, "text/html", b"<b>x</b>", Millis(0)),
            Err(Refused::NotText)
        );
        assert_eq!(
            c.on_received(&ab, DEV, "text/plain", &[0xc3], Millis(0)),
            Err(Refused::NotUtf8)
        );
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text(""), Millis(0)),
            Err(Refused::Empty)
        );
    }

    #[test]
    fn text_is_passed_on_unchanged() {
        let ab = granted();
        let s = "  line one\r\n\tünï ✓ \u{200b}\n";
        let out = auto()
            .on_local_copy(&ab, DEV, &ClipboardItem::text(s), Millis(0))
            .unwrap();
        assert_eq!(out.as_str(), s);
    }

    #[test]
    fn control_characters_are_refused_both_ways_but_not_tab_and_line_ends() {
        let ab = granted();
        for bad in [
            '\0', '\u{7}', '\u{8}', '\u{b}', '\u{c}', '\u{1b}', '\u{1f}', '\u{7f}', '\u{80}',
            '\u{9b}', '\u{9f}',
        ] {
            let text = format!("ls{bad}[31m");
            assert_eq!(
                auto().send_now(&ab, DEV, &ClipboardItem::text(&text), Millis(0)),
                Err(Refused::ControlCharacters),
                "{bad:?}"
            );
            assert_eq!(
                auto().on_received(&ab, DEV, "text/plain", text.as_bytes(), Millis(0)),
                Err(Refused::ControlCharacters),
                "{bad:?}"
            );
        }
        // Tab and line ends are text; so are bidi marks and zero-width joiners,
        // which Arabic, Hebrew and emoji need.
        let fine = "a\tb\r\nc\u{200d}\u{200f}\u{a0}";
        assert_eq!(
            auto().on_received(&ab, DEV, "text/plain", fine.as_bytes(), Millis(0)),
            Ok(fine.to_string())
        );
    }

    /// The other clipboard may have changed since, and this side cannot know.
    #[test]
    fn a_person_may_send_the_same_text_again_but_not_past_the_rate_limit() {
        let ab = granted();
        let mut c = SharedClipboard::new();
        c.set_mode(ClipboardMode::OnDemand);
        let item = ClipboardItem::text("again");
        for n in 0..RATE_MAX_ITEMS {
            assert!(c.send_now(&ab, DEV, &item, Millis(n as u64)).is_ok());
        }
        assert_eq!(
            c.send_now(&ab, DEV, &item, Millis(100)),
            Err(Refused::RateLimited)
        );
    }

    #[test]
    fn rate_limit_uses_the_given_clock() {
        let ab = granted();
        let mut c = auto();
        for i in 0..RATE_MAX_ITEMS {
            c.on_local_copy(
                &ab,
                DEV,
                &ClipboardItem::text(&format!("a{i}")),
                Millis(i as u64),
            )
            .unwrap();
        }
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text("over"), Millis(100)),
            Err(Refused::RateLimited)
        );
        // A refused item does not use up the window or get remembered.
        assert!(c
            .on_local_copy(
                &ab,
                DEV,
                &ClipboardItem::text("over"),
                Millis(RATE_WINDOW_MS + 10)
            )
            .is_ok());
    }

    #[test]
    fn incoming_is_rate_limited_too() {
        let ab = granted();
        let mut c = auto();
        for i in 0..RATE_MAX_ITEMS {
            c.on_received(
                &ab,
                DEV,
                "text/plain",
                format!("r{i}").as_bytes(),
                Millis(0),
            )
            .unwrap();
        }
        assert_eq!(
            c.on_received(&ab, DEV, "text/plain", b"more", Millis(1)),
            Err(Refused::RateLimited)
        );
    }

    #[test]
    fn debug_never_contains_the_text() {
        let secret = "correct-horse-battery-staple";
        let item = ClipboardItem::text(secret);
        let ab = granted();
        let out = auto().on_local_copy(&ab, DEV, &item, Millis(0)).unwrap();
        for s in [
            format!("{item:?}"),
            format!("{item:#?}"),
            format!("{out:?}"),
            format!("{out:#?}"),
            format!("{:?}", Some(&out)),
            format!("{:?}", auto()),
        ] {
            assert!(!s.contains(secret), "{s}");
            assert!(!s.contains("horse"), "{s}");
        }
        assert!(format!("{out:?}").contains(&secret.len().to_string()));
        // Refusals carry no text either.
        let r = format!("{:?}", Refused::Sensitive);
        assert!(!r.contains(secret));
    }

    #[test]
    fn end_session_forgets_hashes_keeps_mode() {
        let ab = granted();
        let mut c = auto();
        c.on_received(&ab, DEV, "text/plain", b"x", Millis(0))
            .unwrap();
        c.end_session();
        assert_eq!(c.mode(), ClipboardMode::Auto);
        assert!(c
            .on_local_copy(&ab, DEV, &ClipboardItem::text("x"), Millis(1))
            .is_ok());
    }

    #[test]
    fn consent_is_exclusive_session_only_and_never_times_out() {
        let mut ab = Abilities::new(store());
        let prompt = request_clipboard(&mut ab, DEV, "Laptop").unwrap();
        assert_eq!(prompt.ability(), Ability::Clipboard);
        assert_eq!(prompt.scope(), Scope::Session);
        assert_eq!(prompt.text(), "Laptop wants to share your clipboard");
        let id = prompt.id();
        // Second request: Busy; the first stays.
        assert_eq!(
            request_clipboard(&mut ab, "dev-2", "Phone").unwrap_err(),
            RequestError::Busy
        );
        assert_eq!(ab.prompt().unwrap().id(), id);
        // Nothing is granted while the prompt is open.
        assert!(!ab.is_granted(DEV, Ability::Clipboard));
        let mut c = auto();
        assert_eq!(
            c.on_local_copy(&ab, DEV, &ClipboardItem::text("x"), Millis(u64::MAX)),
            Err(Refused::NotAllowed)
        );
        // Deny grants nothing.
        ab.decide(id, false);
        assert!(!ab.is_granted(DEV, Ability::Clipboard));
    }

    #[test]
    fn clipboard_never_allows_always() {
        assert!(!Ability::Clipboard.allows_always());
        let mut ab = Abilities::new(store());
        assert_eq!(
            ab.request(DEV, "Laptop", Ability::Clipboard, Scope::Always)
                .unwrap_err(),
            RequestError::AlwaysNotOffered(Ability::Clipboard)
        );
    }

    #[test]
    fn stop_revokes() {
        let mut ab = granted();
        assert!(ab.stop(DEV, Ability::Clipboard));
        assert_eq!(
            auto().on_local_copy(&ab, DEV, &ClipboardItem::text("x"), Millis(0)),
            Err(Refused::NotAllowed)
        );
    }
}
