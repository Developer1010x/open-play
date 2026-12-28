//! What the receiver must show for as long as another device can type and
//! click here. A pure function of the session: it takes no text but the
//! sender's name, which `check_name` already passed.

use crate::input::session::{InputSession, SessionState};

/// What to tell the person about taking control back.
pub const TAKE_BACK_HINT: &str =
    "To take control back, press Stop. The other device's own keyboard can also press Ctrl+Alt+Shift+Esc.";

/// The indicator for one session.
#[derive(Clone, PartialEq, Eq)]
pub struct Indicator {
    name: String,
    keyboard: bool,
    pointer: bool,
    paused: bool,
}

impl std::fmt::Debug for Indicator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Indicator { .. }")
    }
}

impl Indicator {
    /// `Some` while the session is starting, active or paused; `None`
    /// otherwise. The session becomes active only after the receiver has
    /// confirmed that it drew this.
    pub fn for_session(session: &InputSession) -> Option<Self> {
        let paused = match session.state() {
            SessionState::Starting | SessionState::Active => false,
            SessionState::Suspended(_) => true,
            _ => return None,
        };
        Some(Self {
            name: session.name().to_string(),
            // One `Input` grant covers both device classes today.
            keyboard: true,
            pointer: true,
            paused,
        })
    }

    pub fn sender_name(&self) -> &str {
        &self.name
    }
    pub fn keyboard(&self) -> bool {
        self.keyboard
    }
    pub fn pointer(&self) -> bool {
        self.pointer
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    /// Always true: there is always a way to stop.
    pub fn stop_available(&self) -> bool {
        true
    }
    pub fn take_back_hint(&self) -> &'static str {
        TAKE_BACK_HINT
    }

    /// The sentence to show: who is controlling this computer, with what, and
    /// whether it is paused. It marks the name as chosen by the sender.
    pub fn text(&self) -> String {
        let what = match (self.keyboard, self.pointer) {
            (true, true) => "keyboard and mouse",
            (true, false) => "keyboard",
            (false, true) => "mouse",
            (false, false) => "nothing",
        };
        let pause = if self.paused { " (paused)" } else { "" };
        format!(
            "{} (name chosen by the sender) is controlling this computer with its {what}{pause}",
            self.name
        )
    }
}
