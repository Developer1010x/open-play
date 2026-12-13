//! The sending half: a small switch that decides whether this device's own
//! keyboard and mouse are being sent. It plays nothing and owns no injector.

use thiserror::Error;

use crate::input::OutboundInput;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderState {
    Idle,
    Armed,
    Capturing,
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SenderError {
    #[error("not armed")]
    NotArmed,
    #[error("already armed or capturing")]
    AlreadyArmed,
}

/// Idle, Armed, Capturing, Released. Armed needs an [`AuthenticatedGranted`];
/// Released is reached locally, with no message to the other device first.
#[derive(Debug)]
pub struct SenderInput {
    state: SenderState,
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
        }
    }

    pub fn state(&self) -> SenderState {
        self.state
    }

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

    /// Returns the event to send, only while capturing.
    pub fn capture(&self, event: InputEvent) -> Option<OutboundInput> {
        (self.state == SenderState::Capturing).then(|| OutboundInput::new(event))
    }

    /// Give the keyboard and mouse back to this device now. Needs no network
    /// round trip. True if it changed anything.
    pub fn release(&mut self) -> bool {
        match self.state {
            SenderState::Armed | SenderState::Capturing => {
                self.state = SenderState::Released;
                true
            }
            _ => false,
        }
    }
}
