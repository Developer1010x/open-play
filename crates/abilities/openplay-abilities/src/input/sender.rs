//! The sending half: a small switch that decides whether this device's own
//! keyboard and mouse are being sent. It plays nothing and owns no injector.

use std::collections::BTreeSet;

use thiserror::Error;

use crate::input::{OutboundInput, MAX_HELD};
use crate::platform::InputEvent;
use crate::Ability;

/// Proof that the receiver granted [`Ability::Input`] and proved itself over
/// the authenticated session. Not `Clone`: each arming uses one.
pub struct AuthenticatedGranted(());

impl std::fmt::Debug for AuthenticatedGranted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthenticatedGranted { .. }")
    }
}

impl AuthenticatedGranted {
    /// `proof_verified` is the result of the sender's own check of the
    /// receiver's proof (the same one it makes before trusting a
    /// `SessionAccept`). `None` for anything but a verified Input grant.
    pub fn new(ability: Ability, proof_verified: bool) -> Option<Self> {
        (ability == Ability::Input && proof_verified).then_some(Self(()))
    }
}

/// The states of the sending switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderState {
    Idle,
    Armed,
    Capturing,
    Released,
}

/// Why the switch refused a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SenderError {
    #[error("not armed")]
    NotArmed,
    #[error("already armed or capturing")]
    AlreadyArmed,
}

/// Idle, Armed, Capturing, Released. Armed needs an [`AuthenticatedGranted`];
/// Released is reached locally, with no message to the other device first.
pub struct SenderInput {
    state: SenderState,
    /// What was sent as pressed and not yet as released: (is_button, code).
    down: BTreeSet<(bool, u32)>,
}

impl std::fmt::Debug for SenderInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SenderInput { .. }")
    }
}

impl Default for SenderInput {
    fn default() -> Self {
        Self::new()
    }
}

impl SenderInput {
    pub fn new() -> Self {
        Self {
            state: SenderState::Idle,
            down: BTreeSet::new(),
        }
    }

    pub fn state(&self) -> SenderState {
        self.state
    }

    /// From `Idle` or `Released` to `Armed`. Refused in any other state.
    pub fn arm(&mut self, granted: AuthenticatedGranted) -> Result<(), SenderError> {
        let AuthenticatedGranted(()) = granted;
        match self.state {
            SenderState::Idle | SenderState::Released => {
                self.state = SenderState::Armed;
                Ok(())
            }
            _ => Err(SenderError::AlreadyArmed),
        }
    }

    /// The pointer left this screen: start sending.
    pub fn begin_capture(&mut self) -> Result<(), SenderError> {
        if self.state == SenderState::Armed {
            self.state = SenderState::Capturing;
            Ok(())
        } else {
            Err(SenderError::NotArmed)
        }
    }

    /// Returns the event to send, only while capturing. Remembers which keys
    /// and buttons it has sent as down. Past `MAX_HELD` the press is not sent.
    pub fn capture(&mut self, event: InputEvent) -> Option<OutboundInput> {
        if self.state != SenderState::Capturing {
            return None;
        }
        let tracked = match event {
            InputEvent::Key { code, pressed } => Some((false, code, pressed)),
            InputEvent::Button { code, pressed } => Some((true, code, pressed)),
            _ => None,
        };
        if let Some((is_button, code, pressed)) = tracked {
            if pressed {
                if self.down.len() >= MAX_HELD && !self.down.contains(&(is_button, code)) {
                    return None;
                }
                self.down.insert((is_button, code));
            } else {
                self.down.remove(&(is_button, code));
            }
        }
        Some(OutboundInput::new(event))
    }

    /// Give the keyboard and mouse back to this device now. Needs no network
    /// round trip. Returns the releases for everything still sent as down,
    /// to send if the link is up; the receiver also releases by itself.
    /// Empty if there was nothing to do.
    pub fn release(&mut self) -> Vec<OutboundInput> {
        match self.state {
            SenderState::Armed | SenderState::Capturing => {
                self.state = SenderState::Released;
                std::mem::take(&mut self.down)
                    .into_iter()
                    .map(|(is_button, code)| {
                        OutboundInput::new(if is_button {
                            InputEvent::Button {
                                code,
                                pressed: false,
                            }
                        } else {
                            InputEvent::Key {
                                code,
                                pressed: false,
                            }
                        })
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}
