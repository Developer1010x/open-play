//! Shared Keyboard and Mouse, first slice: tier 1 tests of the pure logic
//! with a fake injector and an injected clock. No portal, no transport.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use openplay_abilities::input::{
    check_button, check_key_press, is_take_back, AuthenticatedGranted, Cooldowns, DropReason,
    Epoch, HeldKeys, InboundInput, InputConfig, InputDecision, InputError, InputHost, InputSession,
    Millis, Outcome, Press, Reject, SenderError, SenderInput, SenderState, SessionState,
    SessionToken, SuspendReason, COOLDOWN_BASE_MS, COOLDOWN_MAX_MS, MAX_HELD, NEVER_KEYS,
    TAKE_BACK_HINT,
};
use openplay_abilities::input::{EndReason as End, Reject as Rj};
use openplay_abilities::platform::{InputEvent, InputInjector, ServiceError};
use openplay_abilities::{Abilities, Ability, Outcome as Grant, Scope};

mod common;
use common::{LAPTOP, PHONE};

const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
const ESC: u32 = 1;
const A: u32 = 30;
const LEFT: u32 = 0x110;

fn t(ms: u64) -> Millis {
    Millis(ms)
}

fn key(code: u32, pressed: bool) -> InputEvent {
    InputEvent::Key { code, pressed }
}

#[derive(Clone, Default)]
struct Log {
    attempts: Arc<Mutex<Vec<InputEvent>>>,
    fail: Arc<AtomicBool>,
    /// Fail this many of the next attempts, then work again.
    fail_n: Arc<AtomicUsize>,
    yielding: bool,
}

impl Log {
    fn events(&self) -> Vec<InputEvent> {
        self.attempts.lock().unwrap().clone()
    }
    /// What is still pressed, judged from every attempt made.
    fn held(&self) -> BTreeSet<(bool, u32)> {
        let mut held = BTreeSet::new();
        for e in self.events() {
            match e {
                InputEvent::Key { code, pressed } => {
                    if pressed {
                        held.insert((false, code));
                    } else {
                        held.remove(&(false, code));
                    }
                }
                InputEvent::Button { code, pressed } => {
                    if pressed {
                        held.insert((true, code));
                    } else {
                        held.remove(&(true, code));
                    }
                }
                _ => {}
            }
        }
        held
    }
}

impl InputInjector for Log {
    fn inject(&self, event: InputEvent) -> impl Future<Output = Result<(), ServiceError>> + Send {
        let me = self.clone();
        async move {
            if me.yielding {
                tokio::task::yield_now().await;
            }
            me.attempts.lock().unwrap().push(event);
            // Count one planned failure down, if any are left. A plain compare-and-swap
            // loop: `fetch_update` is deprecated on the newest Rust and `try_update`
            // does not exist on the 1.88 minimum, so neither name works on both.
            let mut skip = false;
            let mut n = me.fail_n.load(Ordering::SeqCst);
            while n > 0 {
                match me
                    .fail_n
                    .compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst)
                {
                    Ok(_) => {
                        skip = true;
                        break;
                    }
                    Err(now) => n = now,
                }
            }
            if skip || me.fail.load(Ordering::SeqCst) {
                Err(ServiceError::Refused)
            } else {
                Ok(())
            }
        }
    }
}

struct Rig {
    _base: common::Rig,
    a: Abilities,
    host: InputHost<Log>,
    log: Log,
    tok: SessionToken,
    epoch: Epoch,
}

impl Rig {
    fn with(config: InputConfig, log: Log) -> Self {
        let mut base = common::Rig::new();
        let fresh = base.new_abilities();
        let a = std::mem::replace(&mut base.abilities, fresh);
        Rig {
            _base: base,
            a,
            host: InputHost::new(log.clone(), config),
            log,
            tok: SessionToken::new(1),
            epoch: Epoch::new(0),
        }
    }

    fn idle() -> Self {
        Self::with(InputConfig::default(), Log::default())
    }

    async fn active() -> Self {
        Self::active_with(InputConfig::default(), Log::default()).await
    }

    async fn active_with(config: InputConfig, log: Log) -> Self {
        let mut r = Self::with(config, log);
        r.start(LAPTOP, 1, 0).await;
        r
    }

    /// Request, Allow, backend ok, indicator shown.
    async fn start(&mut self, device: &str, tok: u64, now: u64) {
        let token = SessionToken::new(tok);
        let ticket = self
            .host
            .request(&mut self.a, device, "Laptop", token, Scope::Session, t(now))
            .unwrap();
        assert_eq!(self.host.state(), SessionState::Prompted);
        let d = self
            .host
            .decide(&mut self.a, ticket.prompt, true, t(now))
            .await;
        assert_eq!(d, InputDecision::Allowed);
        assert_eq!(self.host.state(), SessionState::Starting);
        self.host
            .backend_result(&mut self.a, token, ticket.epoch, Ok(()), t(now))
            .await;
        assert_eq!(self.host.state(), SessionState::Starting);
        let o = self
            .host
            .indicator_result(&mut self.a, token, ticket.epoch, true, t(now))
            .await;
        assert_eq!(o, Outcome::Started);
        assert_eq!(self.host.state(), SessionState::Active);
        self.tok = token;
        self.epoch = ticket.epoch;
    }

    async fn ev(&mut self, e: InputEvent, now: u64) -> Outcome {
        self.host
            .handle_event(
                &mut self.a,
                self.tok,
                self.epoch,
                InboundInput::untrusted(e),
                t(now),
            )
            .await
    }

    async fn tick(&mut self, now: u64) -> Outcome {
        self.host.tick(&mut self.a, t(now)).await
    }

    /// Holds Ctrl, Shift, the left button and A.
    async fn hold_some(&mut self) {
        for e in [
            key(CTRL, true),
            key(SHIFT, true),
            InputEvent::Button {
                code: LEFT,
                pressed: true,
            },
            key(A, true),
        ] {
            assert_eq!(self.ev(e, 0).await, Outcome::Forwarded);
        }
        assert_eq!(self.log.held().len(), 4);
    }

    fn allow_other(&mut self, device: &str, ability: Ability) {
        let id = self
            .a
            .request(device, "Phone", ability, Scope::Session)
            .unwrap()
            .id();
        assert!(matches!(self.a.decide(id, true), Grant::Granted(_)));
    }
}

// 1. Own grant ---------------------------------------------------------

#[tokio::test]
async fn other_grants_give_no_input() {
    let mut r = Rig::idle();
    r.allow_other(LAPTOP, Ability::Cast);
    r.allow_other(LAPTOP, Ability::Link);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .expect("still has to be asked");
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert!(r.a.prompt().is_some());
    let _ = tk;
}

#[tokio::test]
async fn input_with_always_is_refused() {
    let mut r = Rig::idle();
    let e = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Always,
            t(0),
        )
        .unwrap_err();
    assert_eq!(e, InputError::AlwaysNotOffered);
    assert_eq!(r.host.state(), SessionState::Idle);
    assert!(r.a.prompt().is_none());
}

#[tokio::test]
async fn stop_clears_the_grant_and_the_session() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    r.host.revoke(&mut r.a, LAPTOP, t(5)).await;
    assert_eq!(r.host.state(), SessionState::Idle);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert_eq!(r.host.last_end().map(|(_, e)| e), Some(End::Revoked));
    assert!(r.log.held().is_empty());
}

#[tokio::test]
async fn a_grant_removed_behind_the_hosts_back_ends_it_before_anything_is_played() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    r.a.stop(LAPTOP, Ability::Input);
    let before = r.log.events().len();
    let o = r.ev(key(30, false), 1).await;
    assert_eq!(o, Outcome::Ended(End::Revoked));
    assert!(r.log.held().is_empty());
    // Only releases were played after the Stop.
    assert!(r.log.events()[before..].iter().all(|e| matches!(
        e,
        InputEvent::Key { pressed: false, .. } | InputEvent::Button { pressed: false, .. }
    )));
}

#[tokio::test]
async fn denying_grants_nothing_and_starts_nothing() {
    let mut r = Rig::idle();
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    let d = r.host.decide(&mut r.a, tk.prompt, false, t(0)).await;
    assert_eq!(d, InputDecision::Denied);
    assert_eq!(r.host.state(), SessionState::Idle);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
}

// 2. Token binding -----------------------------------------------------

#[tokio::test]
async fn events_from_another_token_or_epoch_are_dropped() {
    let mut r = Rig::active().await;
    let other = SessionToken::new(99);
    let o = r
        .host
        .handle_event(
            &mut r.a,
            other,
            r.epoch,
            InboundInput::untrusted(key(A, true)),
            t(1),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    let o = r
        .host
        .handle_event(
            &mut r.a,
            r.tok,
            Epoch::new(77),
            InboundInput::untrusted(key(A, true)),
            t(1),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    assert!(r.log.events().is_empty());
    assert_eq!(r.host.state(), SessionState::Active);
}

#[tokio::test]
async fn the_same_device_id_on_a_second_connection_gets_nothing() {
    let mut r = Rig::active().await;
    let e = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(2),
            Scope::Session,
            t(1),
        )
        .unwrap_err();
    assert_eq!(e, InputError::Busy);
    let o = r
        .host
        .handle_event(
            &mut r.a,
            SessionToken::new(2),
            r.epoch,
            InboundInput::untrusted(key(A, true)),
            t(1),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    assert!(r.log.events().is_empty());
}

#[tokio::test]
async fn already_granted_for_a_different_token_is_not_granted() {
    let mut r = Rig::idle();
    r.allow_other(LAPTOP, Ability::Input);
    let e = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(5),
            Scope::Session,
            t(0),
        )
        .unwrap_err();
    assert_eq!(e, InputError::AlreadyGranted);
    assert_eq!(r.host.state(), SessionState::Idle);
    let o = r
        .host
        .handle_event(
            &mut r.a,
            SessionToken::new(5),
            Epoch::new(1),
            InboundInput::untrusted(key(A, true)),
            t(0),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    assert!(r.log.events().is_empty());
}

#[tokio::test]
async fn a_stale_epoch_cannot_act_after_a_new_session_starts() {
    let mut r = Rig::active().await;
    let (old_tok, old_epoch) = (r.tok, r.epoch);
    r.host.disconnected(&mut r.a, old_tok, t(1)).await;
    assert_eq!(r.host.state(), SessionState::Idle);
    // Same token reused by a new connection: still a new epoch.
    r.start(LAPTOP, 1, 10).await;
    assert!(r.epoch > old_epoch);
    let o = r
        .host
        .handle_event(
            &mut r.a,
            old_tok,
            old_epoch,
            InboundInput::untrusted(key(A, true)),
            t(11),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    assert!(r.log.events().is_empty());
}

// 3. State machine -----------------------------------------------------

#[tokio::test]
async fn a_session_is_active_only_after_grant_backend_and_indicator() {
    let mut r = Rig::idle();
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    r.tok = SessionToken::new(1);
    r.epoch = tk.epoch;
    // Prompted: events are not played.
    assert_eq!(
        r.ev(key(A, true), 0).await,
        Outcome::Dropped(DropReason::NotActive)
    );
    r.host.decide(&mut r.a, tk.prompt, true, t(0)).await;
    // Starting without backend or indicator.
    assert_eq!(
        r.ev(key(A, true), 0).await,
        Outcome::Dropped(DropReason::NotActive)
    );
    // Indicator first, then backend: still needs both.
    r.host
        .indicator_result(&mut r.a, r.tok, r.epoch, true, t(0))
        .await;
    assert_eq!(r.host.state(), SessionState::Starting);
    assert_eq!(
        r.host
            .backend_result(&mut r.a, r.tok, r.epoch, Ok(()), t(0))
            .await,
        Outcome::Started
    );
    assert_eq!(r.ev(key(A, true), 0).await, Outcome::Forwarded);
    assert!(r.host.indicator().is_some());
}

#[tokio::test]
async fn no_indicator_means_no_session() {
    let mut r = Rig::idle();
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    r.host.decide(&mut r.a, tk.prompt, true, t(0)).await;
    r.host
        .backend_result(&mut r.a, SessionToken::new(1), tk.epoch, Ok(()), t(0))
        .await;
    let o = r
        .host
        .indicator_result(&mut r.a, SessionToken::new(1), tk.epoch, false, t(0))
        .await;
    assert_eq!(o, Outcome::Ended(End::IndicatorUnavailable));
    assert_eq!(r.host.state(), SessionState::Idle);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert!(r.log.events().is_empty());
}

#[tokio::test]
async fn a_refusing_portal_ends_the_session_and_the_grant() {
    let mut r = Rig::idle();
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    r.host.decide(&mut r.a, tk.prompt, true, t(0)).await;
    let o = r
        .host
        .backend_result(
            &mut r.a,
            SessionToken::new(1),
            tk.epoch,
            Err(ServiceError::Refused),
            t(0),
        )
        .await;
    assert_eq!(o, Outcome::Ended(End::PortalRefused));
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert_eq!(r.host.state(), SessionState::Idle);
}

#[test]
fn ended_is_terminal_for_the_session() {
    let mut s = InputSession::start(
        SessionToken::new(1),
        Epoch::new(1),
        LAPTOP,
        "Laptop",
        InputConfig::default(),
        t(0),
    )
    .unwrap();
    assert_eq!(s.state(), SessionState::Prompted);
    s.granted(t(0));
    s.backend_result(true, t(0));
    s.indicator_result(true, t(0));
    assert_eq!(s.state(), SessionState::Active);
    s.end(End::Disconnected);
    assert_eq!(s.state(), SessionState::Ended(End::Disconnected));
    // Nothing brings it back.
    s.granted(t(1));
    s.backend_result(true, t(1));
    s.indicator_result(true, t(1));
    s.set_prompt_open(true, t(1));
    s.set_prompt_open(false, t(2));
    assert_eq!(s.state(), SessionState::Ended(End::Disconnected));
    let step = s.process(InboundInput::untrusted(key(A, true)), t(2));
    assert_eq!(step.outcome, Outcome::Dropped(DropReason::NotActive));
    assert!(step.inject.is_empty());
    assert!(s.end(End::Revoked).inject.is_empty());
    assert_eq!(s.state(), SessionState::Ended(End::Disconnected));
}

#[test]
fn a_session_needs_a_checked_name() {
    for bad in ["", "evil\u{202e}name", "a\nb"] {
        let r = InputSession::start(
            SessionToken::new(1),
            Epoch::new(1),
            LAPTOP,
            bad,
            InputConfig::default(),
            t(0),
        );
        assert!(r.is_err(), "{bad:?}");
    }
}

// 4. Exclusive slot ----------------------------------------------------

#[tokio::test]
async fn a_second_request_gets_busy_and_never_replaces_the_first() {
    let mut r = Rig::idle();
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    let e = r
        .host
        .request(
            &mut r.a,
            PHONE,
            "Phone",
            SessionToken::new(2),
            Scope::Session,
            t(0),
        )
        .unwrap_err();
    assert_eq!(e, InputError::Busy);
    assert_eq!(r.a.prompt().unwrap().device_id(), LAPTOP);
    r.host.decide(&mut r.a, tk.prompt, true, t(0)).await;
    r.host
        .backend_result(&mut r.a, SessionToken::new(1), tk.epoch, Ok(()), t(0))
        .await;
    r.host
        .indicator_result(&mut r.a, SessionToken::new(1), tk.epoch, true, t(0))
        .await;
    let e = r
        .host
        .request(
            &mut r.a,
            PHONE,
            "Phone",
            SessionToken::new(2),
            Scope::Session,
            t(1),
        )
        .unwrap_err();
    assert_eq!(e, InputError::Busy);
    assert_eq!(r.host.state(), SessionState::Active);
}

#[tokio::test]
async fn ending_one_device_never_ends_anothers_grant() {
    let mut r = Rig::active().await;
    r.allow_other(PHONE, Ability::Cast);
    r.allow_other(PHONE, Ability::Clipboard);
    assert!(r.host.take_back(&mut r.a, t(1)).await);
    assert!(r.a.is_granted(PHONE, Ability::Cast));
    assert!(r.a.is_granted(PHONE, Ability::Clipboard));
    // Revoking an unrelated device does not touch the session either.
    let mut r = Rig::active().await;
    r.host.revoke(&mut r.a, PHONE, t(1)).await;
    r.host.forget_device(&mut r.a, PHONE, t(1)).await;
    r.host
        .disconnected(&mut r.a, SessionToken::new(42), t(1))
        .await;
    assert_eq!(r.host.state(), SessionState::Active);
}

// 5. Suspend on prompt -------------------------------------------------

#[tokio::test]
async fn an_open_prompt_pauses_releases_and_resumes_after() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    // A different ability asks: a prompt opens.
    let pid =
        r.a.request(PHONE, "Phone", Ability::Clipboard, Scope::Session)
            .unwrap()
            .id();
    let o = r.host.sync(&mut r.a, t(1)).await;
    assert_eq!(o, Outcome::Suspended);
    assert_eq!(
        r.host.state(),
        SessionState::Suspended(SuspendReason::PromptOpen)
    );
    assert!(r.log.held().is_empty());
    let n = r.log.events().len();
    assert_eq!(
        r.ev(key(A, true), 2).await,
        Outcome::Dropped(DropReason::Suspended)
    );
    assert_eq!(r.log.events().len(), n);
    assert!(r.host.indicator().unwrap().is_paused());
    // Closing the prompt resumes; held keys stay released.
    r.a.decide(pid, false);
    assert_eq!(r.host.sync(&mut r.a, t(3)).await, Outcome::Resumed);
    assert_eq!(r.host.state(), SessionState::Active);
    assert_eq!(r.ev(key(A, true), 4).await, Outcome::Forwarded);
}

#[tokio::test]
async fn the_cast_prompt_flag_pauses_too() {
    let mut r = Rig::active().await;
    r.host.set_cast_prompt_open(true);
    assert_eq!(r.host.sync(&mut r.a, t(1)).await, Outcome::Suspended);
    assert_eq!(
        r.ev(key(A, true), 2).await,
        Outcome::Dropped(DropReason::Suspended)
    );
    r.host.set_cast_prompt_open(false);
    assert_eq!(r.host.sync(&mut r.a, t(3)).await, Outcome::Resumed);
    assert_eq!(r.ev(key(A, true), 4).await, Outcome::Forwarded);
}

#[test]
fn a_session_that_finishes_starting_during_a_prompt_starts_paused() {
    let mut s = InputSession::start(
        SessionToken::new(1),
        Epoch::new(1),
        LAPTOP,
        "Laptop",
        InputConfig::default(),
        t(0),
    )
    .unwrap();
    s.granted(t(0));
    s.set_prompt_open(true, t(0));
    s.backend_result(true, t(0));
    s.indicator_result(true, t(0));
    assert_eq!(
        s.state(),
        SessionState::Suspended(SuspendReason::PromptOpen)
    );
}

// 6. Tracker -----------------------------------------------------------

#[test]
fn the_tracker_ignores_repeats_and_unmatched_releases_and_caps() {
    let mut h = HeldKeys::new();
    assert_eq!(h.press_key(A), Press::New);
    assert_eq!(h.press_key(A), Press::Repeat);
    assert!(!h.release_key(31));
    assert!(!h.release_button(A));
    assert!(h.release_key(A));
    assert!(h.is_empty());
    for code in 0..MAX_HELD as u32 {
        assert_eq!(h.press_key(code + 2), Press::New);
    }
    assert_eq!(h.press_key(200), Press::Full);
    assert_eq!(h.press_button(LEFT), Press::Full);
    assert_eq!(h.len(), MAX_HELD);
}

#[test]
fn release_all_is_exact_and_in_a_stable_order() {
    let mut h = HeldKeys::new();
    h.press_key(30);
    h.press_button(0x111);
    h.press_key(29);
    h.press_button(LEFT);
    h.press_key(16);
    let expected = vec![
        key(16, false),
        key(29, false),
        key(30, false),
        InputEvent::Button {
            code: LEFT,
            pressed: false,
        },
        InputEvent::Button {
            code: 0x111,
            pressed: false,
        },
    ];
    assert_eq!(h.release_all(), expected);
    assert!(h.is_empty());
    assert!(h.release_all().is_empty());
}

#[tokio::test]
async fn the_session_plays_repeats_and_unmatched_releases_never() {
    let mut r = Rig::active().await;
    assert_eq!(r.ev(key(A, true), 0).await, Outcome::Forwarded);
    assert_eq!(
        r.ev(key(A, true), 0).await,
        Outcome::Dropped(DropReason::Repeat)
    );
    assert_eq!(
        r.ev(key(31, false), 0).await,
        Outcome::Dropped(DropReason::UnmatchedRelease)
    );
    assert_eq!(r.log.events(), vec![key(A, true)]);
    let mut r = Rig::active().await;
    for c in 0..MAX_HELD as u32 {
        assert_eq!(r.ev(key(c + 2, true), 0).await, Outcome::Forwarded);
    }
    assert_eq!(
        r.ev(key(110, true), 0).await,
        Outcome::Dropped(DropReason::HeldFull)
    );
}

// 7. Release-all on every exit ----------------------------------------

#[derive(Clone, Copy, Debug)]
enum Exit {
    Disconnect,
    TakeBack,
    Revoke,
    Forget,
    Violation,
    RateLimit,
    WatchdogEnd,
    Idle,
    PortalFailure,
    Suspend,
    Chord,
}

#[tokio::test]
async fn nothing_is_held_after_any_exit() {
    let config = InputConfig {
        idle_end_ms: 5_000,
        ..InputConfig::default()
    };
    for exit in [
        Exit::Disconnect,
        Exit::TakeBack,
        Exit::Revoke,
        Exit::Forget,
        Exit::Violation,
        Exit::RateLimit,
        Exit::WatchdogEnd,
        Exit::Idle,
        Exit::PortalFailure,
        Exit::Suspend,
        Exit::Chord,
    ] {
        let mut r = Rig::active_with(config, Log::default()).await;
        r.hold_some().await;
        let tok = r.tok;
        match exit {
            Exit::Disconnect => r.host.disconnected(&mut r.a, tok, t(1)).await,
            Exit::TakeBack => {
                r.host.take_back(&mut r.a, t(1)).await;
            }
            Exit::Revoke => r.host.revoke(&mut r.a, LAPTOP, t(1)).await,
            Exit::Forget => r.host.forget_device(&mut r.a, LAPTOP, t(1)).await,
            Exit::Violation => {
                r.ev(
                    InputEvent::PointerMotion {
                        dx: f64::NAN,
                        dy: 0.0,
                    },
                    1,
                )
                .await;
            }
            Exit::RateLimit => {
                for i in 0..400 {
                    let o = r.ev(key(A + 1, i % 2 == 0), 1).await;
                    if matches!(o, Outcome::Ended(_)) {
                        break;
                    }
                }
            }
            Exit::WatchdogEnd => {
                r.tick(20_000).await;
            }
            Exit::Idle => {
                r.host.heartbeat(r.tok, r.epoch, t(4_900));
                r.tick(5_000).await;
            }
            Exit::PortalFailure => {
                r.log.fail.store(true, Ordering::SeqCst);
                r.ev(key(A + 1, true), 1).await;
            }
            Exit::Suspend => r.host.set_cast_prompt_open(true),
            Exit::Chord => {
                r.ev(key(ALT, true), 1).await;
                r.ev(key(ESC, true), 1).await;
            }
        }
        if matches!(exit, Exit::Suspend) {
            r.host.sync(&mut r.a, t(1)).await;
            assert!(matches!(r.host.state(), SessionState::Suspended(_)));
        } else {
            assert_eq!(r.host.state(), SessionState::Idle, "{exit:?}");
            assert!(r.host.last_end().is_some(), "{exit:?}");
            assert!(!r.a.is_granted(LAPTOP, Ability::Input), "{exit:?}");
        }
        assert!(r.log.held().is_empty(), "{exit:?}");
    }
}

#[tokio::test]
async fn end_reasons_are_the_expected_ones() {
    let cases: [(Exit, End); 5] = [
        (Exit::Disconnect, End::Disconnected),
        (Exit::Violation, End::ProtocolViolation),
        (Exit::RateLimit, End::RateLimited),
        (Exit::WatchdogEnd, End::WatchdogExpired),
        (Exit::PortalFailure, End::PortalRefused),
    ];
    for (exit, want) in cases {
        let mut r = Rig::active().await;
        r.hold_some().await;
        let tok = r.tok;
        match exit {
            Exit::Disconnect => r.host.disconnected(&mut r.a, tok, t(1)).await,
            Exit::Violation => {
                r.ev(
                    InputEvent::Scroll {
                        dx: 0.0,
                        dy: f64::INFINITY,
                    },
                    1,
                )
                .await;
            }
            Exit::RateLimit => {
                for i in 0..400 {
                    r.ev(key(A + 1, i % 2 == 0), 1).await;
                }
            }
            Exit::WatchdogEnd => {
                r.tick(10_000).await;
            }
            _ => {
                r.log.fail.store(true, Ordering::SeqCst);
                r.ev(key(A + 1, true), 1).await;
            }
        }
        assert_eq!(r.host.last_end().map(|(_, e)| e), Some(want), "{exit:?}");
    }
}

// 8. Serialised driver -------------------------------------------------

#[tokio::test]
async fn no_inject_follows_release_all() {
    // Every order of: accept an event, end, then a late event.
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [2, 1, 0],
        [1, 2, 0],
        [2, 0, 1],
    ] {
        let log = Log {
            yielding: true,
            ..Log::default()
        };
        let r = Rig::active_with(InputConfig::default(), log).await;
        let (tok, epoch) = (r.tok, r.epoch);
        let log = r.log.clone();
        let shared = tokio::sync::Mutex::new((r.a, r.host));
        let accept = async {
            let mut g = shared.lock().await;
            let (a, h) = &mut *g;
            h.handle_event(a, tok, epoch, InboundInput::untrusted(key(A, true)), t(1))
                .await
        };
        let end = async {
            let mut g = shared.lock().await;
            let (a, h) = &mut *g;
            h.take_back(a, t(1)).await;
            Outcome::Nothing
        };
        let late = async {
            let mut g = shared.lock().await;
            let (a, h) = &mut *g;
            h.handle_event(
                a,
                tok,
                epoch,
                InboundInput::untrusted(key(A + 1, true)),
                t(1),
            )
            .await
        };
        let mut futs: Vec<std::pin::Pin<Box<dyn Future<Output = Outcome> + '_>>> =
            vec![Box::pin(accept), Box::pin(end), Box::pin(late)];
        // Poll in the given order, one at a time, to fix the lock order.
        let mut done = Vec::new();
        for i in order {
            let f = std::mem::replace(&mut futs[i], Box::pin(std::future::pending()));
            done.push(f.await);
        }
        let events = log.events();
        assert!(log.held().is_empty(), "{order:?}");
        // After the last release of the end, nothing else was played.
        if let Some(last) = events.last() {
            assert!(
                matches!(last, InputEvent::Key { pressed: false, .. }),
                "{order:?}"
            );
        }
        // And a late event after the end is dropped.
        let end_pos = order.iter().position(|&x| x == 1).unwrap();
        let late_pos = order.iter().position(|&x| x == 2).unwrap();
        if late_pos > end_pos {
            assert_eq!(done[late_pos], Outcome::Dropped(DropReason::WrongSession));
        }
    }
}

#[tokio::test]
async fn concurrent_tasks_through_one_lock_keep_the_order() {
    let log = Log {
        yielding: true,
        ..Log::default()
    };
    let r = Rig::active_with(InputConfig::default(), log).await;
    let (tok, epoch) = (r.tok, r.epoch);
    let log = r.log.clone();
    let shared = tokio::sync::Mutex::new((r.a, r.host));
    let ev = |code: u32, pressed: bool| {
        let shared = &shared;
        async move {
            let mut g = shared.lock().await;
            let (a, h) = &mut *g;
            h.handle_event(
                a,
                tok,
                epoch,
                InboundInput::untrusted(key(code, pressed)),
                t(1),
            )
            .await
        }
    };
    let end = async {
        let mut g = shared.lock().await;
        let (a, h) = &mut *g;
        h.take_back(a, t(1)).await
    };
    tokio::join!(
        ev(A, true),
        ev(A + 1, true),
        end,
        ev(A + 2, true),
        ev(A, false)
    );
    assert!(log.held().is_empty());
    let last = log.events().last().copied();
    assert!(matches!(
        last,
        None | Some(InputEvent::Key { pressed: false, .. })
    ));
}

#[tokio::test]
async fn a_failing_release_does_not_stop_the_others() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    r.log.fail.store(true, Ordering::SeqCst);
    r.host.take_back(&mut r.a, t(1)).await;
    // Every release was attempted even though each one failed.
    assert!(r.log.held().is_empty());
}

// 12. Validation -------------------------------------------------------

#[tokio::test]
async fn keys_not_on_the_allowlist_are_refused() {
    let mut r = Rig::active().await;
    for code in [99u32, 116, 142, 143, 205, 247, 0, 84, 119, 127, 400, 0x2ff] {
        assert_eq!(
            r.ev(key(code, true), 0).await,
            Outcome::Rejected(Rj::NotAllowed),
            "{code}"
        );
    }
    for code in NEVER_KEYS {
        assert!(check_key_press(code, &HeldKeys::new()).is_err());
    }
    assert!(r.log.events().is_empty());
    assert_eq!(r.ev(key(A, true), 0).await, Outcome::Forwarded);
}

#[tokio::test]
async fn codes_that_do_not_fit_i32_are_refused_before_any_cast() {
    let mut r = Rig::active().await;
    for code in [0x8000_0000u32, u32::MAX, i32::MAX as u32 + 1] {
        assert_eq!(
            r.ev(key(code, true), 0).await,
            Outcome::Rejected(Reject::OutOfRange)
        );
        assert_eq!(
            r.ev(
                InputEvent::Button {
                    code,
                    pressed: true
                },
                0
            )
            .await,
            Outcome::Rejected(Reject::OutOfRange)
        );
        assert_eq!(
            r.ev(key(code, false), 0).await,
            Outcome::Dropped(DropReason::UnmatchedRelease)
        );
    }
    assert!(r.log.events().is_empty());
}

#[tokio::test]
async fn blocked_chords_are_never_played() {
    // Ctrl+Alt+Delete, Ctrl+Alt+F1..F12, Super+L.
    let mut blocked: Vec<(Vec<u32>, u32)> =
        vec![(vec![CTRL, ALT], 111), (vec![125], 38), (vec![126], 38)];
    for f in (59..=68).chain([87, 88]) {
        blocked.push((vec![CTRL, ALT], f));
        blocked.push((vec![97, 100], f));
    }
    for (mods, last) in blocked {
        let mut r = Rig::active().await;
        for m in &mods {
            assert_eq!(r.ev(key(*m, true), 0).await, Outcome::Forwarded);
        }
        assert_eq!(
            r.ev(key(last, true), 0).await,
            Outcome::Rejected(Reject::BlockedChord),
            "{mods:?} {last}"
        );
        assert!(!r.log.events().contains(&key(last, true)));
        // Its release has nothing to match.
        assert_eq!(
            r.ev(key(last, false), 0).await,
            Outcome::Dropped(DropReason::UnmatchedRelease)
        );
    }
    // The same keys alone, or with one modifier, are fine.
    let mut r = Rig::active().await;
    assert_eq!(r.ev(key(111, true), 0).await, Outcome::Forwarded);
    assert_eq!(r.ev(key(CTRL, true), 0).await, Outcome::Forwarded);
    assert_eq!(r.ev(key(59, true), 0).await, Outcome::Forwarded);
    assert_eq!(r.ev(key(125, true), 0).await, Outcome::Forwarded);
    assert_eq!(r.ev(key(A, true), 0).await, Outcome::Forwarded);
}

#[test]
fn chord_and_button_checks_stand_alone() {
    let mut h = HeldKeys::new();
    h.press_key(125);
    assert_eq!(check_key_press(38, &h), Err(Reject::BlockedChord));
    assert_eq!(check_key_press(A, &h), Ok(()));
    assert_eq!(check_button(0x10f), Err(Reject::NotAllowed));
    assert_eq!(check_button(0x118), Err(Reject::NotAllowed));
    assert_eq!(check_button(u32::MAX), Err(Reject::OutOfRange));
    for b in 0x110..=0x117 {
        assert_eq!(check_button(b), Ok(()));
    }
}

#[tokio::test]
async fn buttons_outside_the_mouse_range_are_refused() {
    let mut r = Rig::active().await;
    for code in [0u32, 30, 0x10f, 0x118, 0x2ff] {
        assert_eq!(
            r.ev(
                InputEvent::Button {
                    code,
                    pressed: true
                },
                0
            )
            .await,
            Outcome::Rejected(Reject::NotAllowed)
        );
    }
    assert_eq!(
        r.ev(
            InputEvent::Button {
                code: LEFT,
                pressed: true
            },
            0
        )
        .await,
        Outcome::Forwarded
    );
}

#[tokio::test]
async fn non_finite_motion_and_scroll_end_the_session() {
    for e in [
        InputEvent::PointerMotion {
            dx: f64::NAN,
            dy: 0.0,
        },
        InputEvent::PointerMotion {
            dx: 0.0,
            dy: f64::NEG_INFINITY,
        },
        InputEvent::Scroll {
            dx: f64::INFINITY,
            dy: 0.0,
        },
        InputEvent::Scroll {
            dx: 0.0,
            dy: f64::NAN,
        },
    ] {
        let mut r = Rig::active().await;
        r.hold_some().await;
        assert_eq!(r.ev(e, 1).await, Outcome::Ended(End::ProtocolViolation));
        assert!(r.log.held().is_empty());
        assert!(!r.log.events().iter().any(|e| matches!(
            e,
            InputEvent::PointerMotion { .. } | InputEvent::Scroll { .. }
        )));
    }
}

#[tokio::test]
async fn finite_values_are_clamped_per_event_and_per_tick() {
    let mut r = Rig::active().await;
    // One huge step, then a tick: clamped per event.
    assert_eq!(
        r.ev(
            InputEvent::PointerMotion {
                dx: 1e300,
                dy: -1e300
            },
            1
        )
        .await,
        Outcome::Coalesced
    );
    r.tick(20).await;
    assert_eq!(
        r.log.events(),
        vec![InputEvent::PointerMotion {
            dx: 500.0,
            dy: -500.0
        }]
    );
    // Several big steps in one tick: clamped to the per-tick limit.
    let mut r = Rig::active().await;
    for ms in 1..4 {
        r.ev(InputEvent::PointerMotion { dx: 500.0, dy: 0.0 }, ms)
            .await;
    }
    r.tick(20).await;
    assert_eq!(
        r.log.events(),
        vec![InputEvent::PointerMotion {
            dx: 1000.0,
            dy: 0.0
        }]
    );
    // Scroll is clamped too.
    let mut r = Rig::active().await;
    r.ev(InputEvent::Scroll { dx: 1e9, dy: -1e9 }, 1).await;
    assert_eq!(
        r.log.events(),
        vec![InputEvent::Scroll {
            dx: 100.0,
            dy: -100.0
        }]
    );
}

#[tokio::test]
async fn motion_coalesces_and_keeps_its_order_before_a_key() {
    let mut r = Rig::active().await;
    for ms in 1..4 {
        assert_eq!(
            r.ev(InputEvent::PointerMotion { dx: 1.0, dy: 2.0 }, ms)
                .await,
            Outcome::Coalesced
        );
    }
    assert_eq!(r.ev(key(A, true), 4).await, Outcome::Forwarded);
    assert_eq!(
        r.log.events(),
        vec![InputEvent::PointerMotion { dx: 3.0, dy: 6.0 }, key(A, true)]
    );
    // After the tick interval the next motion plays at once.
    assert_eq!(
        r.ev(InputEvent::PointerMotion { dx: 1.0, dy: 0.0 }, 100)
            .await,
        Outcome::Forwarded
    );
}

// 13. Rate limits ------------------------------------------------------

#[tokio::test]
async fn a_burst_of_motion_is_dropped_not_fatal() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    let mut dropped = 0;
    for _ in 0..2000 {
        match r
            .ev(InputEvent::PointerMotion { dx: 1.0, dy: 1.0 }, 1)
            .await
        {
            Outcome::Dropped(DropReason::OverBudget) => dropped += 1,
            Outcome::Ended(_) => panic!("a one-window burst must not end the session"),
            _ => {}
        }
    }
    assert!(dropped >= 1000);
    assert_eq!(r.host.state(), SessionState::Active);
    assert_eq!(r.log.held().len(), 4);
}

#[tokio::test]
async fn a_sustained_flood_ends_the_session_and_releases_everything() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    let mut ended = None;
    'outer: for window in 0..5u64 {
        for _ in 0..1500 {
            let now = window * 1_000 + 1;
            if let Outcome::Ended(why) = r
                .ev(InputEvent::PointerMotion { dx: 1.0, dy: 1.0 }, now)
                .await
            {
                ended = Some((window, why));
                break 'outer;
            }
        }
    }
    assert_eq!(ended, Some((2, End::RateLimited)));
    assert!(r.log.held().is_empty());
    assert_eq!(r.host.state(), SessionState::Idle);
}

#[tokio::test]
async fn a_key_flood_still_ends_at_once() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    let mut ended = false;
    for i in 0..400 {
        if let Outcome::Ended(End::RateLimited) = r.ev(key(A + 1, i % 2 == 0), 1).await {
            ended = true;
            break;
        }
    }
    assert!(ended);
    assert!(r.log.held().is_empty());
}

#[tokio::test]
async fn the_budget_comes_back_each_window_and_buttons_have_their_own() {
    let mut r = Rig::active().await;
    for i in 0..200 {
        assert_ne!(
            r.ev(key(A, i % 2 == 0), 10).await,
            Outcome::Ended(End::RateLimited)
        );
    }
    // Keys are spent, but buttons are a separate budget.
    assert_eq!(
        r.ev(
            InputEvent::Button {
                code: LEFT,
                pressed: true
            },
            10
        )
        .await,
        Outcome::Forwarded
    );
    // A new window: keys work again.
    assert_eq!(r.ev(key(A, true), 1_500).await, Outcome::Forwarded);
    // Over budget in one window ends it.
    for i in 0..300 {
        r.ev(key(A + 1, i % 2 == 0), 1_500).await;
    }
    assert_eq!(r.host.last_end().map(|(_, e)| e), Some(End::RateLimited));
}

#[tokio::test]
async fn take_back_bypasses_the_rate_limit() {
    let mut r = Rig::active().await;
    for m in [CTRL, ALT, SHIFT] {
        r.ev(key(m, true), 0).await;
    }
    // Spend the whole key budget (200 including the three above).
    for i in 0..197 {
        assert_eq!(r.ev(key(A, i % 2 == 0), 0).await, Outcome::Forwarded);
    }
    assert_eq!(
        r.ev(key(ESC, true), 0).await,
        Outcome::Ended(End::TakenBack)
    );
    assert!(r.log.held().is_empty());
}

// 9. Watchdog ----------------------------------------------------------

#[tokio::test]
async fn silence_with_keys_held_releases_then_ends() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    assert_eq!(r.tick(1_999).await, Outcome::Nothing);
    assert_eq!(r.log.held().len(), 4);
    assert_eq!(r.tick(2_000).await, Outcome::Released);
    assert!(r.log.held().is_empty());
    assert_eq!(r.host.state(), SessionState::Active);
    // Nothing held: further silence only ends it at the longer limit.
    assert_eq!(r.tick(9_999).await, Outcome::Nothing);
    assert_eq!(r.tick(10_000).await, Outcome::Ended(End::WatchdogExpired));
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
}

#[tokio::test]
async fn heartbeats_do_not_keep_keys_held_and_do_not_reset_idle() {
    let config = InputConfig {
        idle_end_ms: 30_000,
        ..InputConfig::default()
    };
    let mut r = Rig::active_with(config, Log::default()).await;
    r.hold_some().await;
    // The link is alive, but nothing is being typed: the keys are released.
    r.host.heartbeat(r.tok, r.epoch, t(1_000));
    assert_eq!(r.tick(1_000).await, Outcome::Nothing);
    r.host.heartbeat(r.tok, r.epoch, t(2_000));
    assert_eq!(r.tick(2_000).await, Outcome::Released);
    assert!(r.log.held().is_empty());
    assert_eq!(r.host.state(), SessionState::Active);
    for s in 3..=29u64 {
        r.host.heartbeat(r.tok, r.epoch, t(s * 1_000));
        let o = r.tick(s * 1_000).await;
        assert!(!matches!(o, Outcome::Ended(_)), "{s}");
    }
    // Heartbeats from another connection do nothing; idle still arrives.
    r.host.heartbeat(SessionToken::new(9), r.epoch, t(30_000));
    r.host.heartbeat(r.tok, r.epoch, t(29_999));
    assert_eq!(r.tick(30_000).await, Outcome::Ended(End::IdleExpired));
}

#[tokio::test]
async fn a_paused_session_still_ends_when_the_sender_goes_silent() {
    let mut r = Rig::active().await;
    r.host.set_cast_prompt_open(true);
    r.host.sync(&mut r.a, t(1)).await;
    assert_eq!(r.tick(10_000).await, Outcome::Ended(End::WatchdogExpired));
}

// 10. Take-back --------------------------------------------------------

#[tokio::test]
async fn the_chord_takes_control_back_and_is_not_forwarded() {
    for mods in [[CTRL, ALT, SHIFT], [97, 100, 54]] {
        let mut r = Rig::active().await;
        for m in mods {
            assert_eq!(r.ev(key(m, true), 0).await, Outcome::Forwarded);
        }
        assert_eq!(
            r.ev(key(ESC, true), 1).await,
            Outcome::Ended(End::TakenBack)
        );
        assert!(!r.log.events().contains(&key(ESC, true)));
        assert!(r.log.held().is_empty());
        // The Escape release comes from the old session and is dropped.
        let n = r.log.events().len();
        assert_eq!(
            r.ev(key(ESC, false), 2).await,
            Outcome::Dropped(DropReason::WrongSession)
        );
        assert_eq!(r.log.events().len(), n);
        assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    }
}

#[tokio::test]
async fn escape_alone_or_with_some_modifiers_is_just_a_key() {
    let mut r = Rig::active().await;
    r.ev(key(CTRL, true), 0).await;
    r.ev(key(ALT, true), 0).await;
    assert_eq!(r.ev(key(ESC, true), 0).await, Outcome::Forwarded);
    assert!(is_take_back(ESC, &{
        let mut h = HeldKeys::new();
        h.press_key(CTRL);
        h.press_key(ALT);
        h.press_key(SHIFT);
        h
    }));
    assert!(!is_take_back(ESC, &HeldKeys::new()));
}

#[tokio::test]
async fn take_back_works_everywhere_and_twice() {
    // Idle: nothing to take back.
    let mut r = Rig::idle();
    assert!(!r.host.take_back(&mut r.a, t(0)).await);
    // Prompted: ends it and closes the prompt.
    r.host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    assert!(r.host.take_back(&mut r.a, t(0)).await);
    assert!(r.a.prompt().is_none());
    assert_eq!(r.host.state(), SessionState::Idle);
    // Suspended.
    let mut r = Rig::active().await;
    r.host.set_cast_prompt_open(true);
    r.host.sync(&mut r.a, t(1)).await;
    assert!(r.host.take_back(&mut r.a, t(2)).await);
    assert!(!r.host.take_back(&mut r.a, t(2)).await);
    // With the grant already gone.
    let mut r = Rig::active().await;
    r.a.stop(LAPTOP, Ability::Input);
    assert!(r.host.take_back(&mut r.a, t(1)).await);
    assert_eq!(r.host.last_end().map(|(_, e)| e), Some(End::TakenBack));
}

#[tokio::test]
async fn after_take_back_a_re_ask_waits_and_needs_a_fresh_prompt() {
    let mut r = Rig::active().await;
    let old_epoch = r.epoch;
    r.host.take_back(&mut r.a, t(100)).await;
    let e = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(200),
        )
        .unwrap_err();
    assert_eq!(e, InputError::Cooldown);
    assert_eq!(
        r.host.cooldown_remaining(LAPTOP, t(200)),
        Some(COOLDOWN_BASE_MS - 100)
    );
    let tk = r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(100 + COOLDOWN_BASE_MS),
        )
        .unwrap();
    assert!(tk.epoch > old_epoch);
    assert!(r.a.prompt().is_some());
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert_eq!(r.host.state(), SessionState::Prompted);
    // The old epoch is still dead.
    let o = r
        .host
        .handle_event(
            &mut r.a,
            SessionToken::new(1),
            old_epoch,
            InboundInput::untrusted(key(A, true)),
            t(6_000),
        )
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
}

// 11. Indicator --------------------------------------------------------

#[tokio::test]
async fn the_indicator_follows_the_session() {
    let mut r = Rig::idle();
    assert!(r.host.indicator().is_none());
    r.start(LAPTOP, 1, 0).await;
    let i = r.host.indicator().unwrap();
    assert_eq!(i.sender_name(), "Laptop");
    assert!(i.keyboard() && i.pointer() && i.stop_available() && !i.is_paused());
    assert_eq!(i.take_back_hint(), TAKE_BACK_HINT);
    assert!(TAKE_BACK_HINT.contains("Stop") && TAKE_BACK_HINT.contains("Ctrl+Alt+Shift+Esc"));
    assert_eq!(
        i.text(),
        "Laptop (name chosen by the sender) is controlling this computer with its keyboard and mouse"
    );
    r.host.set_cast_prompt_open(true);
    r.host.sync(&mut r.a, t(1)).await;
    let i = r.host.indicator().unwrap();
    assert!(i.is_paused());
    assert!(i.text().ends_with("(paused)"));
    r.host.take_back(&mut r.a, t(2)).await;
    assert!(r.host.indicator().is_none());
}

#[tokio::test]
async fn a_hostile_name_gets_no_session() {
    let mut r = Rig::idle();
    for name in ["", "Laptop\u{202e}", "a\u{200b}b", "line\nbreak"] {
        let e = r
            .host
            .request(
                &mut r.a,
                LAPTOP,
                name,
                SessionToken::new(1),
                Scope::Session,
                t(0),
            )
            .unwrap_err();
        assert_eq!(e, InputError::InvalidName, "{name:?}");
    }
    assert!(r.a.prompt().is_none());
}

// 14. Cool-down --------------------------------------------------------

#[tokio::test]
async fn a_deny_starts_a_doubling_cooldown() {
    let mut r = Rig::idle();
    let mut now = 0;
    for strike in 0..4u32 {
        let wait = COOLDOWN_BASE_MS << strike;
        let tk = r
            .host
            .request(
                &mut r.a,
                LAPTOP,
                "Laptop",
                SessionToken::new(1),
                Scope::Session,
                t(now),
            )
            .unwrap();
        assert_eq!(
            r.host.decide(&mut r.a, tk.prompt, false, t(now)).await,
            InputDecision::Denied
        );
        assert_eq!(r.host.cooldown_remaining(LAPTOP, t(now)), Some(wait));
        assert_eq!(
            r.host
                .request(
                    &mut r.a,
                    LAPTOP,
                    "Laptop",
                    SessionToken::new(1),
                    Scope::Session,
                    t(now + wait - 1)
                )
                .unwrap_err(),
            InputError::Cooldown
        );
        now += wait;
    }
    // Another device is not held back, and the wait ends by itself.
    assert!(r
        .host
        .request(
            &mut r.a,
            PHONE,
            "Phone",
            SessionToken::new(2),
            Scope::Session,
            t(0)
        )
        .is_ok());
}

#[test]
fn cooldowns_are_capped_and_per_device_and_ability() {
    let mut c = Cooldowns::default();
    for _ in 0..80 {
        c.record(LAPTOP, Ability::Input, t(0));
    }
    assert_eq!(
        c.remaining(LAPTOP, Ability::Input, t(0)),
        Some(COOLDOWN_MAX_MS)
    );
    assert_eq!(c.remaining(PHONE, Ability::Input, t(0)), None);
    assert_eq!(c.remaining(LAPTOP, Ability::Cast, t(0)), None);
    assert_eq!(
        c.remaining(LAPTOP, Ability::Input, t(COOLDOWN_MAX_MS)),
        None
    );
}

// 15. Idle -------------------------------------------------------------

#[tokio::test]
async fn idle_ends_the_session_and_only_an_event_resets_it() {
    let config = InputConfig {
        idle_end_ms: 4_000,
        watchdog_end_ms: 100_000,
        ..InputConfig::default()
    };
    let mut r = Rig::active_with(config, Log::default()).await;
    assert_eq!(r.tick(3_999).await, Outcome::Nothing);
    r.ev(key(A, true), 3_000).await;
    r.ev(key(A, false), 3_000).await;
    assert_eq!(r.tick(6_999).await, Outcome::Nothing);
    assert_eq!(r.tick(7_000).await, Outcome::Ended(End::IdleExpired));
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
}

// 19/20. Sender half ---------------------------------------------------

#[test]
fn the_sender_arms_only_with_an_authenticated_grant() {
    assert!(AuthenticatedGranted::new(Ability::Input, false).is_none());
    assert!(AuthenticatedGranted::new(Ability::Cast, true).is_none());
    let mut s = SenderInput::new();
    assert_eq!(s.state(), SenderState::Idle);
    assert_eq!(s.begin_capture(), Err(SenderError::NotArmed));
    assert!(s.capture(key(A, true)).is_none());
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    assert!(s.capture(key(A, true)).is_none());
    s.begin_capture().unwrap();
    let out = s.capture(key(A, true)).unwrap();
    assert_eq!(out.event(), key(A, true));
    // Arming again while armed is refused.
    assert_eq!(
        s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap()),
        Err(SenderError::AlreadyArmed)
    );
    // Local release needs no round trip, stops capture and is idempotent.
    assert!(!s.release().is_empty() || s.state() == SenderState::Released);
    assert_eq!(s.state(), SenderState::Released);
    assert!(s.capture(key(A, true)).is_none());
    assert!(s.release().is_empty());
    assert_eq!(s.begin_capture(), Err(SenderError::NotArmed));
    // A new grant is needed to go again.
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    assert_eq!(s.state(), SenderState::Armed);
}

#[test]
fn outbound_and_inbound_are_different_types() {
    let mut s = SenderInput::new();
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    s.begin_capture().unwrap();
    let out = s.capture(key(A, true)).unwrap();
    // Crossing the wire is an explicit step that marks it untrusted.
    let inbound = InboundInput::untrusted(out.event());
    assert_eq!(inbound, InboundInput::untrusted(key(A, true)));
}

// 18. Prompt text ------------------------------------------------------

#[test]
fn the_input_prompt_says_which_way_and_marks_the_name() {
    let mut a = common::Rig::new().abilities;
    let text = a
        .request(LAPTOP, "Laptop", Ability::Input, Scope::Session)
        .unwrap()
        .text();
    assert!(text.contains("(name chosen by the sender)"));
    assert!(text.contains("its keyboard and mouse to control this computer"));
    assert!(text.contains("anything you can do here"));
    // Other prompts are unchanged.
    let id = a.prompt().unwrap().id();
    a.decide(id, false);
    let text = a
        .request(LAPTOP, "Laptop", Ability::Cast, Scope::Session)
        .unwrap()
        .text();
    assert_eq!(text, "Laptop wants to show its screen here");
}

// 16. Privacy ----------------------------------------------------------

#[tokio::test]
async fn debug_output_is_fixed_text_everywhere() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    let step = {
        let mut s = InputSession::start(
            SessionToken::new(0xBEEF),
            Epoch::new(1),
            LAPTOP,
            "Laptop",
            InputConfig::default(),
            t(0),
        )
        .unwrap();
        s.granted(t(0));
        s.take_back()
    };
    assert_eq!(format!("{:?}", r.tok), "SessionToken { .. }");
    assert_eq!(format!("{:#?}", r.tok), "SessionToken { .. }");
    assert_eq!(format!("{:?}", r.host), "InputHost { .. }");
    assert_eq!(format!("{:#?}", r.host), "InputHost { .. }");
    assert_eq!(format!("{:?}", step), "Step { .. }");
    assert_eq!(format!("{:#?}", step), "Step { .. }");
    assert_eq!(format!("{:?}", HeldKeys::new()), "HeldKeys { .. }");
    assert_eq!(format!("{:#?}", HeldKeys::new()), "HeldKeys { .. }");
    assert_eq!(format!("{:?}", Cooldowns::default()), "Cooldowns { .. }");
    let ind = r.host.indicator().unwrap();
    assert_eq!(format!("{:#?}", ind), "Indicator { .. }");
    let inb = InboundInput::untrusted(key(0xBEEF, true));
    assert_eq!(format!("{:?}", inb), "InboundInput { .. }");
    assert_eq!(format!("{:#?}", inb), "InboundInput { .. }");
    let mut s = SenderInput::new();
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    s.begin_capture().unwrap();
    let out = s.capture(key(0xBEEF, true)).unwrap();
    assert_eq!(format!("{:?}", out), "OutboundInput { .. }");
    assert_eq!(
        format!(
            "{:?}",
            AuthenticatedGranted::new(Ability::Input, true).unwrap()
        ),
        "AuthenticatedGranted { .. }"
    );
    // Inside containers.
    assert_eq!(format!("{:?}", vec![HeldKeys::new()]), "[HeldKeys { .. }]");
    assert_eq!(
        format!("{:#?}", vec![HeldKeys::new()]),
        "[\n    HeldKeys { .. },\n]"
    );
    assert_eq!(format!("{:?}", Some(inb)), "Some(InboundInput { .. })");
    assert_eq!(
        format!("{:#?}", Some(out)),
        "Some(\n    OutboundInput { .. },\n)"
    );
}

#[tokio::test]
async fn no_marker_digit_shows_in_any_debug_output() {
    // 0xBEEF = 48879; 7357.25 is a marker delta; 125 (Super) is held.
    let mut r = Rig::active().await;
    r.ev(key(125, true), 0).await;
    r.ev(key(0xBEEF, true), 0).await;
    r.ev(
        InputEvent::PointerMotion {
            dx: 7357.25,
            dy: 7357.25,
        },
        1,
    )
    .await;
    let session = InputSession::start(
        SessionToken::new(48879),
        Epoch::new(48879),
        LAPTOP,
        "Laptop",
        InputConfig::default(),
        t(0),
    )
    .unwrap();
    let mut held = HeldKeys::new();
    held.press_key(125);
    let all = [
        format!("{:?}", r.host),
        format!("{:#?}", session),
        format!("{:#?}", held),
        format!("{:?}", InboundInput::untrusted(key(0xBEEF, true))),
        format!(
            "{:?}",
            InboundInput::untrusted(InputEvent::Scroll {
                dx: 7357.25,
                dy: 0.0
            })
        ),
        format!("{:?}", r.host.indicator()),
        format!("{:?}", r.tok),
        format!("{:?}", Outcome::Rejected(Rj::OutOfRange)),
        format!("{:?}", InputError::Busy),
        format!("{:?}", SenderError::NotArmed),
        format!("{:?}", r.host.state()),
    ];
    for s in all {
        for marker in ["48879", "BEEF", "beef", "7357", "125"] {
            assert!(!s.contains(marker), "{s} contains {marker}");
        }
    }
}

// ---- Second review ---------------------------------------------------

#[tokio::test]
async fn a_dropped_call_cannot_leave_a_dead_session_behind() {
    let log = Log {
        yielding: true,
        ..Log::default()
    };
    let mut r = Rig::active_with(InputConfig::default(), log).await;
    r.hold_some().await;
    {
        let fut = r.host.take_back(&mut r.a, t(100));
        tokio::pin!(fut);
        tokio::select! {
            biased;
            _ = &mut fut => panic!("the injector yields, so this cannot finish"),
            () = std::future::ready(()) => {}
        }
    }
    // The call was dropped mid-inject: the slot is free and the grant gone.
    assert_eq!(r.host.state(), SessionState::Idle);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    assert_eq!(r.host.last_end().map(|(_, e)| e), Some(End::TakenBack));
    assert!(r.host.has_pending_releases());
    let tk = r.host.request(
        &mut r.a,
        LAPTOP,
        "Laptop",
        SessionToken::new(2),
        Scope::Session,
        t(100 + COOLDOWN_BASE_MS),
    );
    assert!(tk.is_ok(), "{tk:?}");
    // The lost releases are played by the next call.
    r.host.sync(&mut r.a, t(100 + COOLDOWN_BASE_MS)).await;
    assert!(!r.host.has_pending_releases());
    assert!(r.log.held().is_empty());
}

#[tokio::test]
async fn a_late_ack_from_an_old_session_cannot_start_a_new_one() {
    let mut r = Rig::idle();
    let a = SessionToken::new(1);
    let b = SessionToken::new(2);
    let ta = r
        .host
        .request(&mut r.a, LAPTOP, "Laptop", a, Scope::Session, t(0))
        .unwrap();
    r.host.decide(&mut r.a, ta.prompt, true, t(0)).await;
    r.host.take_back(&mut r.a, t(1)).await;
    let tb = r
        .host
        .request(&mut r.a, PHONE, "Phone", b, Scope::Session, t(2))
        .unwrap();
    r.host.decide(&mut r.a, tb.prompt, true, t(2)).await;
    assert_eq!(r.host.state(), SessionState::Starting);
    // A's acknowledgements arrive late.
    let o = r
        .host
        .backend_result(&mut r.a, a, ta.epoch, Ok(()), t(3))
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    let o = r
        .host
        .indicator_result(&mut r.a, a, ta.epoch, true, t(3))
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    // Right token, wrong epoch: also ignored.
    let o = r
        .host
        .indicator_result(&mut r.a, b, ta.epoch, true, t(3))
        .await;
    assert_eq!(o, Outcome::Dropped(DropReason::WrongSession));
    assert_eq!(r.host.state(), SessionState::Starting);
    r.host
        .backend_result(&mut r.a, b, tb.epoch, Ok(()), t(4))
        .await;
    assert_eq!(
        r.host
            .indicator_result(&mut r.a, b, tb.epoch, true, t(4))
            .await,
        Outcome::Started
    );
}

#[tokio::test]
async fn one_failed_release_does_not_stop_the_rest_of_a_released_step() {
    let mut r = Rig::active().await;
    r.hold_some().await; // Ctrl 29, A 30, Shift 42, left button
    r.log.fail_n.store(1, Ordering::SeqCst);
    let o = r.tick(2_000).await;
    assert_eq!(o, Outcome::ReleaseFailed);
    assert!(r.host.release_failed());
    let ev = r.log.events();
    for want in [key(29, false), key(30, false), key(42, false)] {
        assert!(ev.contains(&want));
    }
    assert!(ev.contains(&InputEvent::Button {
        code: LEFT,
        pressed: false
    }));
    assert_eq!(r.host.state(), SessionState::Active);
}

#[tokio::test]
async fn one_failed_release_does_not_stop_the_rest_of_a_suspended_step() {
    let mut r = Rig::active().await;
    r.ev(key(CTRL, true), 0).await;
    r.ev(key(SHIFT, true), 0).await;
    r.ev(key(A, true), 0).await;
    r.log.fail_n.store(1, Ordering::SeqCst);
    r.host.set_cast_prompt_open(true);
    let o = r.host.sync(&mut r.a, t(1)).await;
    assert_eq!(o, Outcome::ReleaseFailed);
    let ev = r.log.events();
    assert!(ev.contains(&key(SHIFT, false)));
    assert!(ev.contains(&key(A, false)));
    assert!(matches!(r.host.state(), SessionState::Suspended(_)));
    assert!(r.host.release_failed());
    // A new request clears the flag.
    r.host.take_back(&mut r.a, t(2)).await;
    r.host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(2),
            Scope::Session,
            t(10_000),
        )
        .unwrap();
    assert!(!r.host.release_failed());
}

#[tokio::test]
async fn a_failed_release_at_the_end_still_tries_every_other_one() {
    let mut r = Rig::active().await;
    r.hold_some().await;
    r.log.fail_n.store(1, Ordering::SeqCst);
    r.host.take_back(&mut r.a, t(1)).await;
    assert!(r.host.release_failed());
    assert!(r.log.held().is_empty());
}

#[test]
fn the_sender_releases_what_it_sent_down() {
    let mut s = SenderInput::new();
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    s.begin_capture().unwrap();
    s.capture(key(CTRL, true)).unwrap();
    s.capture(key(A, true)).unwrap();
    s.capture(key(A, false)).unwrap();
    s.capture(InputEvent::Button {
        code: LEFT,
        pressed: true,
    })
    .unwrap();
    s.capture(InputEvent::PointerMotion { dx: 1.0, dy: 1.0 })
        .unwrap();
    let ups: Vec<_> = s.release().into_iter().map(|o| o.event()).collect();
    assert_eq!(
        ups,
        vec![
            key(CTRL, false),
            InputEvent::Button {
                code: LEFT,
                pressed: false
            }
        ]
    );
    assert_eq!(s.state(), SenderState::Released);
    assert!(s.release().is_empty());
}

#[tokio::test]
async fn a_session_stuck_starting_ends_and_frees_the_slot() {
    for backend_first in [false, true] {
        let mut r = Rig::idle();
        let tok = SessionToken::new(1);
        let tk = r
            .host
            .request(&mut r.a, LAPTOP, "Laptop", tok, Scope::Session, t(0))
            .unwrap();
        r.host.decide(&mut r.a, tk.prompt, true, t(0)).await;
        if backend_first {
            r.host
                .backend_result(&mut r.a, tok, tk.epoch, Ok(()), t(0))
                .await;
        }
        assert_eq!(r.tick(59_999).await, Outcome::Nothing);
        let want = if backend_first {
            End::IndicatorUnavailable
        } else {
            End::PortalRefused
        };
        assert_eq!(r.tick(60_000).await, Outcome::Ended(want));
        assert!(!r.a.is_granted(LAPTOP, Ability::Input));
        assert_eq!(r.host.state(), SessionState::Idle);
        assert_eq!(
            r.host
                .request(&mut r.a, LAPTOP, "Laptop", tok, Scope::Session, t(60_001))
                .unwrap_err(),
            InputError::Cooldown
        );
    }
}

#[tokio::test]
async fn a_waiting_prompt_has_no_timeout_but_a_vanished_one_ends_the_session() {
    let mut r = Rig::idle();
    let tok = SessionToken::new(1);
    r.host
        .request(&mut r.a, LAPTOP, "Laptop", tok, Scope::Session, t(0))
        .unwrap();
    // A person who has not answered is never timed out, accepted or denied.
    assert_eq!(r.tick(u64::MAX / 2).await, Outcome::Nothing);
    assert_eq!(r.host.state(), SessionState::Prompted);
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
    // The prompt is withdrawn behind the host's back.
    for how in 0..3 {
        match how {
            0 => {
                r.a.withdraw(LAPTOP);
            }
            1 => r.a.end_session(LAPTOP),
            _ => r.a.forget_device(LAPTOP),
        }
        assert_eq!(
            r.tick(10).await,
            Outcome::Ended(End::PromptWithdrawn),
            "{how}"
        );
        assert_eq!(r.host.state(), SessionState::Idle);
        // Not stuck on Busy: a new request works at once.
        r.host
            .request(&mut r.a, LAPTOP, "Laptop", tok, Scope::Session, t(10))
            .unwrap();
        assert_eq!(r.host.state(), SessionState::Prompted);
    }
}

#[tokio::test]
async fn another_abilitys_prompt_is_never_decided_by_the_input_path() {
    let mut r = Rig::idle();
    r.host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(1),
            Scope::Session,
            t(0),
        )
        .unwrap();
    r.a.withdraw(LAPTOP);
    let other =
        r.a.request(LAPTOP, "Laptop", Ability::Clipboard, Scope::Session)
            .unwrap()
            .id();
    let d = r.host.decide(&mut r.a, other, true, t(1)).await;
    assert_eq!(d, InputDecision::Stale);
    assert!(r.a.prompt().is_some(), "the clipboard prompt is untouched");
    assert!(!r.a.is_granted(LAPTOP, Ability::Clipboard));
    assert!(!r.a.is_granted(LAPTOP, Ability::Input));
}

#[tokio::test]
async fn a_modifier_after_the_key_cannot_complete_a_blocked_chord() {
    for late in [111u32, 14, 83, 59, 88] {
        let mut r = Rig::active().await;
        assert_eq!(r.ev(key(late, true), 0).await, Outcome::Forwarded);
        assert_eq!(r.ev(key(CTRL, true), 0).await, Outcome::Forwarded);
        assert_eq!(r.ev(key(ALT, true), 0).await, Outcome::Forwarded);
        let ev = r.log.events();
        assert_eq!(
            ev,
            vec![
                key(late, true),
                key(CTRL, true),
                key(late, false),
                key(ALT, true)
            ],
            "{late}"
        );
        assert!(!r.log.held().contains(&(false, late)));
        assert_eq!(
            r.ev(key(late, false), 0).await,
            Outcome::Dropped(DropReason::UnmatchedRelease)
        );
    }
    // Super then L, and L then Super.
    let mut r = Rig::active().await;
    r.ev(key(38, true), 0).await;
    r.ev(key(125, true), 0).await;
    assert!(r.log.events().contains(&key(38, false)));
    // Ctrl+Alt+Backspace and keypad dot are blocked in the usual order too.
    for code in [14u32, 83] {
        let mut r = Rig::active().await;
        r.ev(key(CTRL, true), 0).await;
        r.ev(key(ALT, true), 0).await;
        assert_eq!(
            r.ev(key(code, true), 0).await,
            Outcome::Rejected(Reject::BlockedChord)
        );
    }
}

#[tokio::test]
async fn only_accepted_events_reset_idle() {
    let config = InputConfig {
        idle_end_ms: 4_000,
        watchdog_end_ms: 100_000,
        ..InputConfig::default()
    };
    let mut r = Rig::active_with(config, Log::default()).await;
    // Rejected, unmatched and repeated events at 3 s do not count.
    assert!(matches!(
        r.ev(key(99, true), 3_000).await,
        Outcome::Rejected(_)
    ));
    assert!(matches!(
        r.ev(key(A, false), 3_000).await,
        Outcome::Dropped(_)
    ));
    assert_eq!(r.tick(3_999).await, Outcome::Nothing);
    assert_eq!(r.tick(4_000).await, Outcome::Ended(End::IdleExpired));
}

#[tokio::test]
async fn every_end_but_a_disconnect_starts_a_cooldown() {
    for exit in [
        Exit::Violation,
        Exit::RateLimit,
        Exit::WatchdogEnd,
        Exit::Revoke,
        Exit::PortalFailure,
    ] {
        let mut r = Rig::active().await;
        match exit {
            Exit::Violation => {
                r.ev(
                    InputEvent::PointerMotion {
                        dx: f64::NAN,
                        dy: 0.0,
                    },
                    1,
                )
                .await;
            }
            Exit::RateLimit => {
                for i in 0..400 {
                    r.ev(key(A + 1, i % 2 == 0), 1).await;
                }
            }
            Exit::WatchdogEnd => {
                r.tick(20_000).await;
            }
            Exit::Revoke => r.host.revoke(&mut r.a, LAPTOP, t(1)).await,
            _ => {
                r.log.fail.store(true, Ordering::SeqCst);
                r.ev(key(A + 1, true), 1).await;
            }
        }
        assert_eq!(r.host.state(), SessionState::Idle, "{exit:?}");
        assert!(
            r.host.cooldown_remaining(LAPTOP, t(1)).is_some(),
            "{exit:?}"
        );
        let e = r
            .host
            .request(
                &mut r.a,
                LAPTOP,
                "Laptop",
                SessionToken::new(3),
                Scope::Session,
                t(1),
            )
            .unwrap_err();
        assert_eq!(e, InputError::Cooldown, "{exit:?}");
    }
    // A plain disconnect asks for no wait.
    let mut r = Rig::active().await;
    let tok = r.tok;
    r.host.disconnected(&mut r.a, tok, t(1)).await;
    assert!(r
        .host
        .request(
            &mut r.a,
            LAPTOP,
            "Laptop",
            SessionToken::new(3),
            Scope::Session,
            t(1)
        )
        .is_ok());
}

#[tokio::test]
async fn the_chord_is_seen_in_any_order_and_the_cap_cannot_hide_it() {
    // Escape first, modifiers after.
    let mut r = Rig::active().await;
    for k in [ESC, CTRL, ALT] {
        assert_eq!(r.ev(key(k, true), 0).await, Outcome::Forwarded);
    }
    assert_eq!(
        r.ev(key(SHIFT, true), 0).await,
        Outcome::Ended(End::TakenBack)
    );
    assert!(r.log.held().is_empty());
    assert!(!r.log.events().contains(&key(SHIFT, true)));
    // 32 other keys held: the chord still works.
    let mut r = Rig::active().await;
    let mut n = 0;
    let mut code = 2;
    while n < MAX_HELD {
        if ![ESC, CTRL, SHIFT, ALT, 54, 97, 100].contains(&code) && code < 84 {
            assert_eq!(r.ev(key(code, true), 0).await, Outcome::Forwarded);
            n += 1;
        }
        code += 1;
    }
    assert_eq!(
        r.ev(key(110, true), 0).await,
        Outcome::Dropped(DropReason::HeldFull)
    );
    for k in [CTRL, ALT, SHIFT] {
        assert_eq!(r.ev(key(k, true), 0).await, Outcome::Forwarded);
    }
    assert_eq!(
        r.ev(key(ESC, true), 0).await,
        Outcome::Ended(End::TakenBack)
    );
    assert!(r.log.held().is_empty());
}

/// The `input` channel's release-all: everything held is let go at once, the
/// session goes on, and another connection's release-all does nothing.
#[tokio::test]
async fn release_all_from_the_wire_lets_go_of_everything_and_keeps_the_session() {
    use openplay_abilities::input::{encode_release_all, InputMessage, InputReader};
    let mut r = Rig::active().await;
    r.hold_some().await;
    assert!(!r.log.held().is_empty());
    let mut reader = InputReader::new(t(0));
    assert_eq!(
        reader.read(&encode_release_all(), t(10)),
        Ok(InputMessage::ReleaseAll)
    );
    let other = r
        .host
        .release_all(&mut r.a, SessionToken::new(9), r.epoch, t(10))
        .await;
    assert_eq!(other, Outcome::Dropped(DropReason::WrongSession));
    assert!(!r.log.held().is_empty());
    let o = r.host.release_all(&mut r.a, r.tok, r.epoch, t(10)).await;
    assert_eq!(o, Outcome::Released);
    assert!(r.log.held().is_empty());
    assert_eq!(r.host.state(), SessionState::Active);
}
