//! The receiving side: the one slot for a controlling session, and the one
//! ordered path through which everything is played.
//!
//! Every method that can play an event takes `&mut self`, so an accepted
//! event, an end and a release-all can never run at the same moment: whatever
//! comes later finds the session already ended and is dropped. Share the host
//! behind one lock and that holds across tasks too.

use thiserror::Error;

use crate::input::indicator::Indicator;
use crate::input::limits::{Cooldowns, InputConfig, Millis};
use crate::input::session::{DropReason, EndReason, InputSession, Outcome, SessionState, Step};
use crate::input::{Epoch, InboundInput, SessionToken};
use crate::platform::{InputInjector, ServiceError};
use crate::{Abilities, Ability, Outcome as GrantOutcome, PromptId, RequestError, Scope};

/// Why a request got no session. Carries no payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InputError {
    /// Another session holds the slot, or another prompt is open. It is
    /// never replaced.
    #[error("another device is already controlling or asking")]
    Busy,
    /// The device was denied or taken back from a moment ago.
    #[error("asked again too soon")]
    Cooldown,
    /// The device already holds this grant; no new session is made for it.
    #[error("already allowed")]
    AlreadyGranted,
    /// Input can only be allowed for this session.
    #[error("keyboard and mouse can only be allowed for this session")]
    AlwaysNotOffered,
    #[error("only a remembered device can be allowed always")]
    NotRemembered,
    #[error("the sender's name or id is not acceptable")]
    InvalidName,
}

/// What the app needs to show and route after a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptTicket {
    pub prompt: PromptId,
    pub epoch: Epoch,
}

/// What a decision did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputDecision {
    /// Allowed: now start the backend and show the indicator, and report
    /// both (`backend_result`, `indicator_result`).
    Allowed,
    Denied,
    /// Not this session's prompt. Nothing changed.
    Stale,
}

/// The slot and the injector. The injector is given only to the device that
/// will run [`decide`](Self::decide) for `Allow`; the sending half
/// ([`crate::input::SenderInput`]) has none.
pub struct InputHost<J: InputInjector> {
    injector: J,
    config: InputConfig,
    session: Option<InputSession>,
    next_epoch: u64,
    cooldowns: Cooldowns,
    cast_prompt_open: bool,
    last_end: Option<(Epoch, EndReason)>,
}

impl<J: InputInjector> std::fmt::Debug for InputHost<J> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputHost { .. }")
    }
}

impl<J: InputInjector> InputHost<J> {
    pub fn new(injector: J, config: InputConfig) -> Self {
        Self {
            injector,
            config,
            session: None,
            next_epoch: 0,
            cooldowns: Cooldowns::default(),
            cast_prompt_open: false,
            last_end: None,
        }
    }

    pub fn injector(&self) -> &J {
        &self.injector
    }

    pub fn state(&self) -> SessionState {
        self.session
            .as_ref()
            .map_or(SessionState::Idle, InputSession::state)
    }

    /// How the last session ended, until another starts.
    pub fn last_end(&self) -> Option<(Epoch, EndReason)> {
        self.last_end
    }

    pub fn indicator(&self) -> Option<Indicator> {
        self.session.as_ref().and_then(Indicator::for_session)
    }

    /// Milliseconds before `device_id` may ask again, if it must wait.
    pub fn cooldown_remaining(&self, device_id: &str, now: Millis) -> Option<u64> {
        self.cooldowns.remaining(device_id, Ability::Input, now)
    }

    /// The app tells the host when the cast prompt is open (that prompt is
    /// not in [`Abilities`]). Call [`sync`](Self::sync) after.
    pub fn set_cast_prompt_open(&mut self, open: bool) {
        self.cast_prompt_open = open;
    }

    fn matches(&self, token: SessionToken, epoch: Epoch) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.token() == token && s.epoch() == epoch)
    }

    /// A paired device asks to control this computer. `device_id` and
    /// `display_name` are the receiver's own record of the authenticated
    /// connection `token` belongs to, never a value read from input events.
    /// Opens the consent prompt in `abilities`; nothing is granted yet.
    pub fn request(
        &mut self,
        abilities: &mut Abilities,
        device_id: &str,
        display_name: &str,
        token: SessionToken,
        scope: Scope,
        now: Millis,
    ) -> Result<PromptTicket, InputError> {
        if self.session.is_some() {
            return Err(InputError::Busy);
        }
        if self
            .cooldowns
            .remaining(device_id, Ability::Input, now)
            .is_some()
        {
            return Err(InputError::Cooldown);
        }
        let epoch = Epoch(self.next_epoch + 1);
        let session = InputSession::start(token, epoch, device_id, display_name, self.config, now)?;
        let prompt = abilities
            .request(device_id, display_name, Ability::Input, scope)
            .map_err(|e| match e {
                RequestError::Busy => InputError::Busy,
                RequestError::Invalid(_) => InputError::InvalidName,
                RequestError::AlwaysNotOffered(_) => InputError::AlwaysNotOffered,
                RequestError::NotRemembered => InputError::NotRemembered,
                RequestError::AlreadyGranted => InputError::AlreadyGranted,
            })?
            .id();
        self.next_epoch += 1;
        self.session = Some(session);
        self.last_end = None;
        Ok(PromptTicket { prompt, epoch })
    }

    /// The person answered the prompt. The grant is checked again after the
    /// answer; a Stop in between wins.
    pub async fn decide(
        &mut self,
        abilities: &mut Abilities,
        id: PromptId,
        allow: bool,
        now: Millis,
    ) -> InputDecision {
        let ours = self.session.as_ref().is_some_and(|s| {
            s.state() == SessionState::Prompted
                && abilities
                    .prompt()
                    .is_some_and(|p| p.id() == id && p.device_id() == s.device_id())
        });
        if !ours {
            return InputDecision::Stale;
        }
        let device = self
            .session
            .as_ref()
            .map(|s| s.device_id().to_string())
            .unwrap_or_default();
        match abilities.decide(id, allow) {
            GrantOutcome::Granted(g)
                if g.ability == Ability::Input
                    && g.device_id == device
                    && abilities.is_granted(&device, Ability::Input) =>
            {
                if let Some(s) = self.session.as_mut() {
                    s.granted(now);
                }
                self.sync(abilities, now).await;
                InputDecision::Allowed
            }
            GrantOutcome::Granted(_) => {
                abilities.stop(&device, Ability::Input);
                self.session = None;
                InputDecision::Denied
            }
            GrantOutcome::Denied { .. } => {
                self.cooldowns.record(&device, Ability::Input, now);
                self.session = None;
                InputDecision::Denied
            }
            GrantOutcome::Stale => InputDecision::Stale,
        }
    }

    /// The backend (the portal, later) started or refused.
    pub async fn backend_result(
        &mut self,
        abilities: &mut Abilities,
        result: Result<(), ServiceError>,
        now: Millis,
    ) -> Outcome {
        self.enter(abilities, now).await;
        let Some(s) = self.session.as_mut() else {
            return Outcome::Nothing;
        };
        let step = s.backend_result(result.is_ok(), now);
        self.run(abilities, step, now).await
    }

    /// The receiver drew the indicator (`true`) or could not (`false`).
    pub async fn indicator_result(
        &mut self,
        abilities: &mut Abilities,
        shown: bool,
        now: Millis,
    ) -> Outcome {
        self.enter(abilities, now).await;
        let Some(s) = self.session.as_mut() else {
            return Outcome::Nothing;
        };
        let step = s.indicator_result(shown, now);
        self.run(abilities, step, now).await
    }

    /// One event from the sender on connection `token`, epoch `epoch`.
    /// Anything for another token or epoch is dropped untouched.
    pub async fn handle_event(
        &mut self,
        abilities: &mut Abilities,
        token: SessionToken,
        epoch: Epoch,
        event: InboundInput,
        now: Millis,
    ) -> Outcome {
        if !self.matches(token, epoch) {
            return Outcome::Dropped(DropReason::WrongSession);
        }
        if let ended @ Outcome::Ended(_) = self.enter(abilities, now).await {
            return ended;
        }
        let Some(s) = self.session.as_mut() else {
            return Outcome::Dropped(DropReason::NotActive);
        };
        let step = s.process(event, now);
        self.run(abilities, step, now).await
    }

    /// A heartbeat from the sender. Ignored for another token or epoch.
    pub fn heartbeat(&mut self, token: SessionToken, epoch: Epoch, now: Millis) {
        if self.matches(token, epoch) {
            if let Some(s) = self.session.as_mut() {
                s.heartbeat(now);
            }
        }
    }

    /// Call on a timer.
    pub async fn tick(&mut self, abilities: &mut Abilities, now: Millis) -> Outcome {
        if let ended @ Outcome::Ended(_) = self.enter(abilities, now).await {
            return ended;
        }
        let Some(s) = self.session.as_mut() else {
            return Outcome::Nothing;
        };
        let step = s.tick(now);
        self.run(abilities, step, now).await
    }

    /// Re-reads the grant and the open prompts. Call after anything in
    /// `abilities` or the cast prompt changed.
    pub async fn sync(&mut self, abilities: &mut Abilities, now: Millis) -> Outcome {
        self.enter(abilities, now).await
    }

    /// Take control back, from the button, the tray or anywhere else. Works
    /// in every state, is never blocked by a grant or a limit, and is safe to
    /// call twice. True if there was a session.
    pub async fn take_back(&mut self, abilities: &mut Abilities, now: Millis) -> bool {
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        let step = s.take_back();
        self.run(abilities, step, now).await;
        true
    }

    /// The connection `token` went away.
    pub async fn disconnected(
        &mut self,
        abilities: &mut Abilities,
        token: SessionToken,
        now: Millis,
    ) {
        if self.session.as_ref().is_some_and(|s| s.token() == token) {
            self.end_with(abilities, EndReason::Disconnected, now).await;
        }
    }

    /// Stop was pressed for `device_id` (here or on the other device).
    pub async fn revoke(&mut self, abilities: &mut Abilities, device_id: &str, now: Millis) {
        abilities.stop(device_id, Ability::Input);
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.device_id() == device_id)
        {
            self.end_with(abilities, EndReason::Revoked, now).await;
        }
    }

    /// `device_id` was forgotten.
    pub async fn forget_device(&mut self, abilities: &mut Abilities, device_id: &str, now: Millis) {
        abilities.forget_device(device_id);
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.device_id() == device_id)
        {
            self.end_with(abilities, EndReason::Forgotten, now).await;
        }
    }

    async fn end_with(&mut self, abilities: &mut Abilities, reason: EndReason, now: Millis) {
        if let Some(s) = self.session.as_mut() {
            let step = s.end(reason);
            self.run(abilities, step, now).await;
        }
    }

    /// Before anything is played: the grant must still be there, and a
    /// consent prompt anywhere pauses the session.
    async fn enter(&mut self, abilities: &mut Abilities, now: Millis) -> Outcome {
        let open = abilities.prompt().is_some() || self.cast_prompt_open;
        let Some(s) = self.session.as_mut() else {
            return Outcome::Nothing;
        };
        let step = if s.state() != SessionState::Prompted
            && !abilities.is_granted(s.device_id(), Ability::Input)
        {
            s.end(EndReason::Revoked)
        } else {
            s.set_prompt_open(open, now)
        };
        self.run(abilities, step, now).await
    }

    /// The one place anything is played. Events go out in order. If the
    /// system refuses one, the session ends and every release is still
    /// tried, so nothing stays held on this computer.
    async fn run(&mut self, abilities: &mut Abilities, step: Step, now: Millis) -> Outcome {
        let Step { inject, outcome } = step;
        let mut outcome = outcome;
        let ending = matches!(outcome, Outcome::Ended(_));
        for event in inject {
            if self.injector.inject(event).await.is_err() && !ending {
                if let Some(s) = self.session.as_mut() {
                    for release in s.end(EndReason::PortalRefused).inject {
                        let _ = self.injector.inject(release).await;
                    }
                }
                outcome = Outcome::Ended(EndReason::PortalRefused);
                break;
            }
        }
        if let Outcome::Ended(reason) = outcome {
            self.finish(abilities, reason, now);
        }
        outcome
    }

    /// Frees the slot. The grant always goes with the session, so a new
    /// request needs a fresh prompt.
    fn finish(&mut self, abilities: &mut Abilities, reason: EndReason, now: Millis) {
        let Some(s) = self.session.take() else {
            return;
        };
        let device = s.device_id();
        abilities.stop(device, Ability::Input);
        // Only this ability's prompt: another prompt of the same device stays.
        if abilities
            .prompt()
            .is_some_and(|p| p.device_id() == device && p.ability() == Ability::Input)
        {
            abilities.withdraw(device);
        }
        if reason == EndReason::TakenBack {
            self.cooldowns.record(device, Ability::Input, now);
        }
        self.last_end = Some((s.epoch(), reason));
    }
}
