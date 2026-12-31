//! Shared Keyboard and Mouse, first slice (card #90): the rules, with no
//! portal, no network and no window. EXPERIMENTAL, off by default.
//!
//! Built here: the session state machine, the exclusive slot, key and chord
//! checks, the held-key tracker with release-all on every exit, rate limits,
//! a watchdog, take-back, cool-downs, the indicator text and the sending
//! half's switch. All of it is driven with an injected clock and the fake
//! injector. The messages on the `input` data channel are in `wire.rs`.
//! Built since, outside this module: real injectors in `platform/` (the XDG
//! RemoteDesktop portal on Linux, `CGEventPost` on macOS, `SendInput` on
//! Windows) and the receiver's wiring of the channel for touch control from a
//! phone (`openplay-receiver/src/net/input.rs`). On one Mac a tablet's swipes
//! moved the pointer; nothing has been played on Windows.
//! Not built: capture of a desktop's own keyboard and mouse (the InputCapture
//! portal), so no desktop app calls the sending half.
//! See `docs/shared-input-threat-model.md`.
//!
//! **Privacy:** nothing in this module writes anything anywhere, and no type
//! prints a key, a delta or a name in `Debug`. A test scans these files.
//!
//! **Open decision, not made here:** `docs/roadmap.md` says this ability is
//! asked with Allow and then the 6-digit code. This crate implements Allow
//! only (as for every ability), and a remembered sender skips the code at
//! pairing. The owner should decide whether Input needs the code every time;
//! it must never be weaker than the roadmap says.

mod held;
mod host;
mod indicator;
mod keys;
mod limits;
mod sender;
mod session;
mod wire;

pub use held::{HeldKeys, Press, MAX_HELD};
pub use host::{InputDecision, InputError, InputHost, PromptTicket};
pub use indicator::{Indicator, TAKE_BACK_HINT};
pub use keys::{
    check_button, check_key_press, is_take_back, Reject, BTN_FIRST, BTN_LAST, NEVER_KEYS,
    TAKE_BACK_KEY, TAKE_BACK_MODIFIERS,
};
pub use limits::{
    Cooldowns, InputConfig, Millis, BUTTON_BUDGET, COOLDOWN_BASE_MS, COOLDOWN_MAX_MS, KEY_BUDGET,
    MAX_MOTION_PER_EVENT, MAX_MOTION_PER_TICK, MAX_SCROLL_PER_EVENT, MOTION_BUDGET, MOTION_TICK_MS,
    WINDOW_MS,
};
pub use sender::{AuthenticatedGranted, SenderError, SenderInput, SenderState};
pub use session::{
    DropReason, EndReason, InputSession, Outcome, SessionState, Step, SuspendReason,
};
pub use wire::{
    encode_event, encode_heartbeat, encode_release_all, EncodeError, InputMessage, InputReader,
    InputWireError, HEARTBEAT_INTERVAL_MS, INPUT_CHANNEL_LABEL, MAX_CONTROL_PER_WINDOW,
    MAX_INPUT_MESSAGE_BYTES, UNITS_PER_PIXEL,
};

use crate::platform::InputEvent;

/// Receiver-minted, opaque name of one authenticated connection. Never
/// derived from anything the sender sent.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionToken(u64);

impl SessionToken {
    pub fn new(value: u64) -> Self {
        Self(value)
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken { .. }")
    }
}

/// Counts the sessions of one host. An ended epoch never returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Epoch(pub(crate) u64);

impl Epoch {
    /// For tests of [`InputSession`] on its own; a host mints its own.
    pub fn new(value: u64) -> Self {
        Self(value)
    }
}

/// An event that arrived from the other device: untrusted.
#[derive(Clone, Copy, PartialEq)]
pub struct InboundInput(InputEvent);

impl InboundInput {
    /// Wraps an event as it arrived. Nothing is checked here.
    pub fn untrusted(event: InputEvent) -> Self {
        Self(event)
    }
    pub(crate) fn into_inner(self) -> InputEvent {
        self.0
    }
}

impl std::fmt::Debug for InboundInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InboundInput { .. }")
    }
}

/// An event captured here, to send to the other device. There is no
/// conversion to [`InboundInput`]: what goes out and what comes in are
/// different types.
#[derive(Clone, Copy, PartialEq)]
pub struct OutboundInput(InputEvent);

impl OutboundInput {
    pub(crate) fn new(event: InputEvent) -> Self {
        Self(event)
    }
    /// For the transport that will put it on the wire.
    pub fn event(&self) -> InputEvent {
        self.0
    }
}

impl std::fmt::Debug for OutboundInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OutboundInput { .. }")
    }
}
