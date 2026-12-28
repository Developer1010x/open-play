//! The state machine of one controlling session. Pure: it is given events and
//! a clock, and answers with the events to play. It plays nothing itself.

use crate::input::held::{HeldKeys, Press};
use crate::input::keys::{
    check_button, check_key_press, chord_blocked, is_chord_member, is_take_back, Reject,
};
use crate::input::limits::{
    Charge, Class, InputConfig, Limiter, Millis, MAX_MOTION_PER_EVENT, MAX_MOTION_PER_TICK,
    MAX_SCROLL_PER_EVENT, MOTION_TICK_MS,
};
use crate::input::{Epoch, InboundInput, InputError, SessionToken};
use crate::platform::InputEvent;

/// Why a session ended. An ended session never starts again; a new request
/// makes a new epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Disconnected,
    Revoked,
    TakenBack,
    Forgotten,
    RateLimited,
    ProtocolViolation,
    IdleExpired,
    PortalRefused,
    WatchdogExpired,
    /// The receiver could not show the indicator, so nothing was started.
    IndicatorUnavailable,
    /// The consent question went away (withdrawn, or its device ended or was
    /// forgotten) before anyone answered.
    PromptWithdrawn,
}

/// Why a session is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspendReason {
    /// A consent prompt is open on this computer.
    PromptOpen,
}

/// The states of one controlling session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// No session (the host has none).
    Idle,
    /// The consent prompt is open for this session's device.
    Prompted,
    /// Allowed; waiting for the backend and the indicator.
    Starting,
    Active,
    Suspended(SuspendReason),
    Ended(EndReason),
}

/// Why an event was not played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// Not the current session or epoch.
    WrongSession,
    NotActive,
    Suspended,
    /// A press of something already held.
    Repeat,
    /// A release of something this session did not press.
    UnmatchedRelease,
    /// Too many keys held already.
    HeldFull,
    /// Motion or scroll over its budget for this window.
    OverBudget,
}

/// What an operation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to report.
    Nothing,
    /// Played.
    Forwarded,
    /// Merged into pending motion; played on the next tick.
    Coalesced,
    Dropped(DropReason),
    Rejected(Reject),
    /// Everything held was released because the sender went quiet.
    Released,
    /// A release was refused by the system; every other release was still
    /// tried. Tell the person to check that no key is stuck.
    ReleaseFailed,
    Started,
    Suspended,
    Resumed,
    Ended(EndReason),
}

/// The events to play, in order, and what happened.
pub struct Step {
    pub inject: Vec<InputEvent>,
    pub outcome: Outcome,
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Step { .. }")
    }
}

impl Step {
    fn of(outcome: Outcome) -> Self {
        Self {
            inject: Vec::new(),
            outcome,
        }
    }
    fn play(event: InputEvent) -> Self {
        Self {
            inject: vec![event],
            outcome: Outcome::Forwarded,
        }
    }
}

/// One controlling session, bound to a receiver-minted token and epoch. It
/// is never looked up by the device id the sender claimed.
pub struct InputSession {
    token: SessionToken,
    epoch: Epoch,
    device_id: String,
    name: String,
    state: SessionState,
    config: InputConfig,
    held: HeldKeys,
    limiter: Limiter,
    pending: (f64, f64),
    last_flush: Millis,
    last_seen: Millis,
    last_event: Millis,
    granted: bool,
    backend_ok: bool,
    indicator_ok: bool,
    prompt_open: bool,
    starting_since: Millis,
    dropped_over_budget: u64,
}

impl std::fmt::Debug for InputSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputSession { .. }")
    }
}

fn clamp(v: f64, max: f64) -> f64 {
    v.clamp(-max, max)
}

impl InputSession {
    /// A session for a request that has a consent prompt open. The device id
    /// and name must be the receiver's own record of the paired device.
    pub fn start(
        token: SessionToken,
        epoch: Epoch,
        device_id: &str,
        display_name: &str,
        config: InputConfig,
        now: Millis,
    ) -> Result<Self, InputError> {
        openplay_protocol::check_name("display_name", display_name)
            .and_then(|()| openplay_protocol::check_name("device_id", device_id))
            .map_err(|_| InputError::InvalidName)?;
        Ok(Self {
            token,
            epoch,
            device_id: device_id.to_string(),
            name: display_name.to_string(),
            state: SessionState::Prompted,
            config,
            held: HeldKeys::new(),
            limiter: Limiter::new(now, config.flood_windows),
            pending: (0.0, 0.0),
            last_flush: now,
            last_seen: now,
            last_event: now,
            granted: false,
            backend_ok: false,
            indicator_ok: false,
            prompt_open: false,
            starting_since: now,
            dropped_over_budget: 0,
        })
    }

    pub fn token(&self) -> SessionToken {
        self.token
    }
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }
    pub fn state(&self) -> SessionState {
        self.state
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub fn held(&self) -> &HeldKeys {
        &self.held
    }
    /// Motion and scroll events dropped for being over budget.
    pub fn dropped_over_budget(&self) -> u64 {
        self.dropped_over_budget
    }

    fn live(&self) -> bool {
        !matches!(self.state, SessionState::Ended(_))
    }

    /// Ends the session and releases everything it holds. Bypasses every
    /// limit. Ending an ended session does nothing.
    pub fn end(&mut self, reason: EndReason) -> Step {
        if !self.live() {
            return Step::of(Outcome::Dropped(DropReason::NotActive));
        }
        self.pending = (0.0, 0.0);
        self.state = SessionState::Ended(reason);
        Step {
            inject: self.held.release_all(),
            outcome: Outcome::Ended(reason),
        }
    }

    /// Take control back, from a button, the tray or the chord. Works in
    /// every state, never blocked, safe to call twice.
    pub fn take_back(&mut self) -> Step {
        self.end(EndReason::TakenBack)
    }

    /// The person said Allow.
    pub fn granted(&mut self, now: Millis) -> Step {
        if self.state != SessionState::Prompted {
            return Step::of(Outcome::Nothing);
        }
        self.granted = true;
        self.starting_since = now;
        self.state = SessionState::Starting;
        self.reset_timers(now);
        Step::of(Outcome::Nothing)
    }

    /// The backend started (`true`) or refused (`false`).
    pub fn backend_result(&mut self, ok: bool, now: Millis) -> Step {
        if self.state != SessionState::Starting {
            return Step::of(Outcome::Nothing);
        }
        if !ok {
            return self.end(EndReason::PortalRefused);
        }
        self.backend_ok = true;
        self.try_start(now)
    }

    /// The indicator is on screen (`true`) or cannot be drawn (`false`).
    pub fn indicator_result(&mut self, shown: bool, now: Millis) -> Step {
        if self.state != SessionState::Starting {
            return Step::of(Outcome::Nothing);
        }
        if !shown {
            return self.end(EndReason::IndicatorUnavailable);
        }
        self.indicator_ok = true;
        self.try_start(now)
    }

    fn try_start(&mut self, now: Millis) -> Step {
        if self.state != SessionState::Starting
            || !(self.granted && self.backend_ok && self.indicator_ok)
        {
            return Step::of(Outcome::Nothing);
        }
        self.reset_timers(now);
        if self.prompt_open {
            self.state = SessionState::Suspended(SuspendReason::PromptOpen);
            Step::of(Outcome::Suspended)
        } else {
            self.state = SessionState::Active;
            Step::of(Outcome::Started)
        }
    }

    fn reset_timers(&mut self, now: Millis) {
        self.last_seen = now;
        self.last_event = now;
        self.last_flush = now;
    }

    /// Whether any consent prompt is open on this computer (the abilities
    /// prompt, or the cast prompt). Open: pause and release. Closed: resume.
    pub fn set_prompt_open(&mut self, open: bool, now: Millis) -> Step {
        self.prompt_open = open;
        match self.state {
            SessionState::Active if open => {
                self.pending = (0.0, 0.0);
                self.state = SessionState::Suspended(SuspendReason::PromptOpen);
                Step {
                    inject: self.held.release_all(),
                    outcome: Outcome::Suspended,
                }
            }
            SessionState::Suspended(_) if !open => {
                self.reset_timers(now);
                self.state = SessionState::Active;
                Step::of(Outcome::Resumed)
            }
            _ => Step::of(Outcome::Nothing),
        }
    }

    /// The sender is alive. Not an input event: it resets neither idle nor
    /// the held-key watchdog, because a live link does not mean a key is
    /// meant to stay down.
    pub fn heartbeat(&mut self, now: Millis) {
        if self.live() {
            self.last_seen = now;
        }
    }

    /// The sender stopped sending and asked for everything held to be let go
    /// (the `input` channel's release-all). The session goes on; this counts
    /// as hearing from the sender, not as an input event. Only restricts.
    pub fn release_all(&mut self, now: Millis) -> Step {
        if !matches!(
            self.state,
            SessionState::Active | SessionState::Suspended(_)
        ) {
            return Step::of(Outcome::Dropped(DropReason::NotActive));
        }
        self.last_seen = now;
        self.pending = (0.0, 0.0);
        Step {
            inject: self.held.release_all(),
            outcome: Outcome::Released,
        }
    }

    /// Call often (a timer). Plays merged motion, releases held keys of a
    /// silent sender, and ends a session that is silent or idle. Only
    /// restricts.
    pub fn tick(&mut self, now: Millis) -> Step {
        if self.state == SessionState::Starting {
            if now.since(self.starting_since) >= self.config.start_timeout_ms {
                let why = if self.backend_ok {
                    EndReason::IndicatorUnavailable
                } else {
                    EndReason::PortalRefused
                };
                return self.end(why);
            }
            return Step::of(Outcome::Nothing);
        }
        if !matches!(
            self.state,
            SessionState::Active | SessionState::Suspended(_)
        ) {
            return Step::of(Outcome::Nothing);
        }
        let silent = now.since(self.last_seen);
        if silent >= self.config.watchdog_end_ms {
            return self.end(EndReason::WatchdogExpired);
        }
        if self.state != SessionState::Active {
            return Step::of(Outcome::Nothing);
        }
        if now.since(self.last_event) >= self.config.idle_end_ms {
            return self.end(EndReason::IdleExpired);
        }
        // Held keys need real input: heartbeats do not count.
        if now.since(self.last_event) >= self.config.watchdog_release_ms && !self.held.is_empty() {
            self.pending = (0.0, 0.0);
            return Step {
                inject: self.held.release_all(),
                outcome: Outcome::Released,
            };
        }
        match self.flush_motion(now, false) {
            Some(e) => Step::play(e),
            None => Step::of(Outcome::Nothing),
        }
    }

    fn flush_motion(&mut self, now: Millis, force: bool) -> Option<InputEvent> {
        let (dx, dy) = self.pending;
        if dx == 0.0 && dy == 0.0 {
            return None;
        }
        if !force && now.since(self.last_flush) < MOTION_TICK_MS {
            return None;
        }
        self.pending = (0.0, 0.0);
        self.last_flush = now;
        Some(InputEvent::PointerMotion {
            dx: clamp(dx, MAX_MOTION_PER_TICK),
            dy: clamp(dy, MAX_MOTION_PER_TICK),
        })
    }

    /// One event from the sender. The caller has already matched the token
    /// and epoch.
    pub fn process(&mut self, event: InboundInput, now: Millis) -> Step {
        match self.state {
            SessionState::Active => {}
            SessionState::Suspended(_) => return Step::of(Outcome::Dropped(DropReason::Suspended)),
            _ => return Step::of(Outcome::Dropped(DropReason::NotActive)),
        }
        self.last_seen = now;
        let step = self.process_checked(event, now);
        // Only an event that was accepted counts as activity.
        if matches!(step.outcome, Outcome::Forwarded | Outcome::Coalesced) {
            self.last_event = now;
        }
        step
    }

    fn over_budget(&mut self, charge: Charge) -> Option<Step> {
        match charge {
            Charge::Ok => None,
            Charge::Drop => {
                self.dropped_over_budget = self.dropped_over_budget.saturating_add(1);
                Some(Step::of(Outcome::Dropped(DropReason::OverBudget)))
            }
            Charge::End => Some(self.end(EndReason::RateLimited)),
        }
    }

    fn process_checked(&mut self, event: InboundInput, now: Millis) -> Step {
        match event.into_inner() {
            InputEvent::Key { code, pressed } => self.key(code, pressed, now),
            InputEvent::Button { code, pressed } => self.button(code, pressed, now),
            InputEvent::PointerMotion { dx, dy } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return self.end(EndReason::ProtocolViolation);
                }
                let charge = self.limiter.charge(Class::Motion, now);
                if let Some(step) = self.over_budget(charge) {
                    return step;
                }
                self.pending.0 += clamp(dx, MAX_MOTION_PER_EVENT);
                self.pending.1 += clamp(dy, MAX_MOTION_PER_EVENT);
                match self.flush_motion(now, false) {
                    Some(e) => Step::play(e),
                    None => Step::of(Outcome::Coalesced),
                }
            }
            InputEvent::Scroll { dx, dy } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return self.end(EndReason::ProtocolViolation);
                }
                let charge = self.limiter.charge(Class::Motion, now);
                if let Some(step) = self.over_budget(charge) {
                    return step;
                }
                let mut inject: Vec<_> = self.flush_motion(now, true).into_iter().collect();
                inject.push(InputEvent::Scroll {
                    dx: clamp(dx, MAX_SCROLL_PER_EVENT),
                    dy: clamp(dy, MAX_SCROLL_PER_EVENT),
                });
                Step {
                    inject,
                    outcome: Outcome::Forwarded,
                }
            }
        }
    }

    fn key(&mut self, code: u32, pressed: bool, now: Millis) -> Step {
        // The take-back chord is checked before any limit, and is not played.
        if pressed && is_take_back(code, &self.held) {
            return self.take_back();
        }
        let charge = self.limiter.charge(Class::Key, now);
        if let Some(step) = self.over_budget(charge) {
            return step;
        }
        if !pressed {
            let was_held = self.held.release_key(code);
            return self.release(was_held, InputEvent::Key { code, pressed }, now);
        }
        if let Err(r) = check_key_press(code, &self.held) {
            return Step::of(Outcome::Rejected(r));
        }
        // The cap never hides a key of the take-back chord.
        let press = if is_chord_member(code) {
            self.held.press_key_priority(code)
        } else {
            self.held.press_key(code)
        };
        if press != Press::New {
            return self.after_press(press, InputEvent::Key { code, pressed }, now);
        }
        // A modifier that arrives after a key can complete a blocked chord:
        // release that key first, and never play the chord.
        let bad: Vec<u32> = self
            .held
            .key_codes()
            .into_iter()
            .filter(|&k| k != code && chord_blocked(k, &self.held))
            .collect();
        let mut inject: Vec<_> = self.flush_motion(now, true).into_iter().collect();
        for k in bad {
            self.held.release_key(k);
            inject.push(InputEvent::Key {
                code: k,
                pressed: false,
            });
        }
        inject.push(InputEvent::Key { code, pressed });
        Step {
            inject,
            outcome: Outcome::Forwarded,
        }
    }

    fn button(&mut self, code: u32, pressed: bool, now: Millis) -> Step {
        let charge = self.limiter.charge(Class::Button, now);
        if let Some(step) = self.over_budget(charge) {
            return step;
        }
        if !pressed {
            let was_held = self.held.release_button(code);
            return self.release(was_held, InputEvent::Button { code, pressed }, now);
        }
        if let Err(r) = check_button(code) {
            return Step::of(Outcome::Rejected(r));
        }
        let press = self.held.press_button(code);
        self.after_press(press, InputEvent::Button { code, pressed }, now)
    }

    fn release(&mut self, was_held: bool, event: InputEvent, now: Millis) -> Step {
        if !was_held {
            return Step::of(Outcome::Dropped(DropReason::UnmatchedRelease));
        }
        self.ordered(event, now)
    }

    fn after_press(&mut self, press: Press, event: InputEvent, now: Millis) -> Step {
        match press {
            Press::Repeat => Step::of(Outcome::Dropped(DropReason::Repeat)),
            Press::Full => Step::of(Outcome::Dropped(DropReason::HeldFull)),
            Press::New => self.ordered(event, now),
        }
    }

    /// Plays merged motion first, so the order the person made is kept.
    fn ordered(&mut self, event: InputEvent, now: Millis) -> Step {
        let mut inject: Vec<_> = self.flush_motion(now, true).into_iter().collect();
        inject.push(event);
        Step {
            inject,
            outcome: Outcome::Forwarded,
        }
    }
}
