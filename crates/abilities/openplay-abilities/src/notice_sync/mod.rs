//! Notice Sync, first slice (issue #116): the rules for showing a phone's
//! notifications on this computer, with no window and no OS call. Built and
//! unit-tested only.
//!
//! The messages on the `notices` data channel are in `wire.rs`; they are not
//! part of `SignalingMessage` and did not change `PROTOCOL_VERSION`. No app
//! opens that channel yet, so nothing sends a [`RawNotice`] to this code
//! today. Call audio is out of scope.
//!
//! Rules, each with a test:
//!
//! - **Consent first.** Nothing is queued or shown unless
//!   [`Ability::Notices`](crate::Ability::Notices) is granted to the device.
//!   Revoking it empties the queue and withdraws what was shown.
//! - **Nothing allowed by default.** An app must be allowed one by one
//!   ([`AppAllowList`], at most [`MAX_ALLOWED_APPS`]); a notice from any other
//!   app is dropped and counted.
//! - **Text from a phone cannot spoof the UI.** [`sanitize`] strips control,
//!   bidi, zero-width and other hidden characters, and cuts text to hard
//!   limits. An id or app id that breaks the rules is refused, not repaired.
//! - **Bounded.** A global and a per-app rate limit on a clock the caller
//!   owns, and a queue of at most [`MAX_QUEUE`] with drop-oldest. Every drop
//!   has a counter in [`Stats`].
//! - **Replace and withdraw.** A notice with an id already queued or shown
//!   replaces it; [`NoticeMessage::Withdraw`] removes it.
//! - **No text in logs or on disk.** `Debug` for [`Notice`] and [`RawNotice`]
//!   shows lengths only, and this module writes nothing anywhere. Which apps
//!   are allowed is the caller's to store; this module does not.
//!
//! Showing is done through [`NoticeSink`] (the desktop-notification service),
//! with [`FakeNoticeSink`] for tests. No real sink exists yet; it is
//! separate from the older `platform::Notifier`, which has no id and so can
//! neither replace nor withdraw.

mod apps;
mod notice;
mod rate;
mod sink;
mod sync;
#[cfg(test)]
mod tests;
mod wire;

pub use apps::{AllowError, AppAllowList, MAX_ALLOWED_APPS};
pub use notice::{
    sanitize, Notice, NoticeError, RawNotice, MAX_APP_ID_CHARS, MAX_APP_LABEL_CHARS,
    MAX_BODY_CHARS, MAX_ID_CHARS, MAX_RAW_FIELD_BYTES, MAX_TITLE_CHARS,
};
pub use sink::{FakeNoticeSink, NoticeSink, SinkError};
pub use sync::{
    Accepted, Dropped, FlushReport, NoticeMessage, NoticeSync, Stats, GLOBAL_RATE_MAX, MAX_QUEUE,
    MAX_SHOWN_TRACKED, PER_APP_RATE_MAX, RATE_WINDOW_MS,
};
pub use wire::{
    encode_post, encode_withdraw, NoticeReader, NoticeWireError, MAX_NOTICE_MESSAGES_PER_WINDOW,
    MAX_NOTICE_MESSAGE_BYTES, NOTICES_CHANNEL_LABEL, NOTICE_WINDOW_MS,
};
