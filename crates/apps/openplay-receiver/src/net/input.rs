//! Touch control (#199), receiving side: "Let this device control this
//! computer?", the `input` data channel, and the events it carries played
//! into this desktop: through the XDG RemoteDesktop portal on Linux, with
//! `CGEventPost` on macOS and with `SendInput` on Windows. On one Mac a
//! tablet's swipes moved the pointer; Windows has played no event (`platform/macos.rs` and
//! `platform/windows.rs` in `openplay-abilities` say what was run).
//!
//! The rules are `openplay_abilities::input::InputHost`'s: one controlling
//! device at a time, Allow first, then (on Linux) the portal's own dialog,
//! then the indicator on screen, and only then is anything played. Every exit
//! (Stop, the device's Stop, the end of the session, a malformed message, a
//! silent sender, a backend failure) releases every key and button held.
//!
//! On macOS the person must have allowed OpenPlay under Privacy & Security,
//! Accessibility. This never asks macOS to show that dialog and changes no
//! setting: without the permission a request is answered "unsupported" and
//! the log says once where to allow it.
//!
//! The code every time: `input/mod.rs` leaves open whether this ability needs
//! the 6-digit code each time. That is the owner's decision and it is left as
//! it is: this asks for Allow, as every ability does.
//!
//! The host plays into a queue ([`Queue`]); a worker task owns the real
//! injector and plays the queue in order. So every host call finishes at
//! once, under the grants' lock, and nothing is played out of order.
//!
//! No key, button, delta or name of a key is logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use openplay_abilities::input::{
    Epoch, InputConfig, InputError, InputHost, InputMessage, InputReader, Millis, Outcome,
    SessionState, SessionToken, INPUT_CHANNEL_LABEL,
};
use openplay_abilities::platform::{InputEvent, InputInjector, ServiceError};
use openplay_abilities::{Abilities, Ability, PromptId, Scope};
use openplay_pipeline::OpenedChannel;
use openplay_protocol::{AbilityAction, AbilityDenyReason};
use tokio::sync::oneshot;

use super::abilities::{
    answer, clear_ask, edit_view, grant_key, millis_since, now_or_never, take_ask, InputShown,
    PhoneAsk, SharedPhoneView,
};
use super::files::Frames;
use super::*;

/// How often a running `input` channel ticks the host: merged motion is
/// played at most this often, and the watchdogs are checked.
const TICK: Duration = Duration::from_millis(8);

/// The injector the host plays into: a queue to the worker that owns the
/// real one. Empty when no backend runs, and then every event is refused.
#[derive(Clone, Default)]
pub(super) struct Queue(Arc<Mutex<Option<mpsc::UnboundedSender<InputEvent>>>>);

impl Queue {
    fn set(&self, to: Option<mpsc::UnboundedSender<InputEvent>>) {
        if let Ok(mut queue) = self.0.lock() {
            *queue = to;
        }
    }
}

impl InputInjector for Queue {
    fn inject(
        &self,
        event: InputEvent,
    ) -> impl std::future::Future<Output = Result<(), ServiceError>> + Send {
        let queued = self
            .0
            .lock()
            .ok()
            .and_then(|queue| queue.as_ref().map(|tx| tx.send(event).is_ok()))
            .unwrap_or(false);
        async move {
            if queued {
                Ok(())
            } else {
                Err(ServiceError::Failed("no input backend".to_string()))
            }
        }
    }
}

/// What plays the events.
#[derive(Clone)]
pub(super) enum Backend {
    /// No injector on this system: touch control is refused as unsupported.
    // Made only where there is no backend, and in the tests on macOS and
    // Windows.
    #[cfg_attr(
        any(target_os = "linux", target_os = "macos", target_os = "windows"),
        allow(dead_code)
    )]
    None,
    /// The XDG RemoteDesktop portal.
    #[cfg(target_os = "linux")]
    Portal,
    /// `CGEventPost` on macOS, `SendInput` on Windows. Not in a test build:
    /// a test that forgot its fake must not move the pointer of the person
    /// at this computer.
    #[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
    System,
    /// The fake injector; `bool`: whether it starts. Tests and the
    /// `probe` feature (examples/receiver_probe) only.
    #[cfg(any(test, feature = "probe"))]
    Fake(
        Arc<openplay_abilities::platform::fake::FakeInputInjector>,
        bool,
    ),
}

impl Backend {
    fn system() -> Self {
        #[cfg(target_os = "linux")]
        return Backend::Portal;
        #[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
        return Backend::System;
        #[cfg(not(any(
            target_os = "linux",
            all(any(target_os = "macos", target_os = "windows"), not(test))
        )))]
        Backend::None
    }

    /// False if this computer cannot play input now. It only ever refuses:
    /// the question to the person comes after it.
    fn available(&self) -> bool {
        match self {
            Backend::None => false,
            #[cfg(target_os = "linux")]
            Backend::Portal => true,
            #[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
            Backend::System => {
                match openplay_abilities::platform::SystemInputInjector::connect() {
                    Ok(_) => true,
                    Err(e) => {
                        // Once: a device may ask again and again. The text
                        // is the system's state, nothing from the device.
                        static TOLD: AtomicBool = AtomicBool::new(false);
                        if !TOLD.swap(true, Ordering::Relaxed) {
                            warn!("Touch control is refused on this computer: {e}");
                        }
                        false
                    }
                }
            }
            #[cfg(any(test, feature = "probe"))]
            Backend::Fake(..) => true,
        }
    }
}

/// Starts the backend, says whether it did, then plays `events` in order
/// until the queue is dropped. `failed` is called if playing fails.
async fn run_backend(
    backend: Backend,
    events: mpsc::UnboundedReceiver<InputEvent>,
    started: oneshot::Sender<Result<(), ServiceError>>,
    failed: impl FnOnce() + Send,
) {
    match backend {
        Backend::None => {
            let _ = (events, failed);
            let _ = started.send(Err(ServiceError::Failed("no input backend".to_string())));
        }
        #[cfg(target_os = "linux")]
        Backend::Portal => {
            match openplay_abilities::platform::PortalInputInjector::start().await {
                Err(e) => {
                    let _ = started.send(Err(e));
                }
                Ok(injector) => {
                    let _ = started.send(Ok(()));
                    if !play(&injector, events).await {
                        failed();
                    }
                    // Closing the session removes its virtual devices, so
                    // nothing stays held even if a release was refused.
                    injector.close().await;
                }
            }
        }
        #[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
        Backend::System => match openplay_abilities::platform::SystemInputInjector::connect() {
            Err(e) => {
                let _ = started.send(Err(e));
            }
            Ok(injector) => {
                let _ = started.send(Ok(()));
                if !play(&injector, events).await {
                    failed();
                }
                // Lets go of whatever is still down, so nothing stays held
                // even if a release was refused.
                injector.close();
            }
        },
        #[cfg(any(test, feature = "probe"))]
        Backend::Fake(injector, starts) => {
            if !starts {
                let _ = started.send(Err(ServiceError::Refused));
                return;
            }
            let _ = started.send(Ok(()));
            if !play(&*injector, events).await {
                failed();
            }
        }
    }
}

/// False if an event was refused.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    test,
    feature = "probe"
))]
async fn play<J: InputInjector>(
    injector: &J,
    mut events: mpsc::UnboundedReceiver<InputEvent>,
) -> bool {
    let mut first = true;
    while let Some(event) = events.recv().await {
        if injector.inject(event).await.is_err() {
            return false;
        }
        // Once, and not what it was: enough to tell where control stops short.
        if std::mem::take(&mut first) {
            info!("The desktop took the first event of touch control");
        }
    }
    true
}

/// The device that holds or asks for the one slot.
struct Owner {
    connection: ConnectionId,
    token: SessionToken,
    epoch: Epoch,
    device: String,
    reply: ConnectionHandle,
    /// The grant was sent to the device.
    granted: bool,
    /// An answer (deny) was already sent.
    answered: bool,
    /// The window said it drew the indicator.
    drawn: bool,
    /// Dropping it stops the `input` channel's task, which closes it.
    channel: Option<mpsc::UnboundedSender<()>>,
}

pub(super) struct InputState {
    host: InputHost<Queue>,
    owner: Option<Owner>,
    /// The accept rule's flag of each connection: true only while its
    /// session is active.
    flags: HashMap<ConnectionId, Arc<AtomicBool>>,
    next_token: u64,
    cast_prompt: bool,
}

/// Shared by the session loop, the backend's task and the channel's task.
pub(super) struct InputShared {
    state: Mutex<InputState>,
    rules: Arc<files::Rules>,
    pub(super) view: SharedPhoneView,
    queue: Queue,
    started: Instant,
}

impl InputShared {
    fn now(&self) -> Millis {
        millis_since(self.started)
    }

    /// Runs `f` with the slot and the grants, in that order (the one lock
    /// order), then brings the screen and the device up to date.
    fn with<T>(&self, f: impl FnOnce(&mut InputState, &mut Abilities, Millis) -> T) -> Option<T> {
        let mut state = self.state.lock().ok()?;
        self.pause_for_questions(&mut state);
        let out = {
            let mut abilities = self.rules.abilities.lock().ok()?;
            f(&mut state, &mut abilities, self.now())
        };
        self.reconcile(&mut state);
        Some(out)
    }

    /// Any question on screen pauses the session: the cast prompt or code
    /// (from the status), and whatever the window shows (a files offer, a
    /// clipboard or ability question, an Apple prompt). The host checks
    /// this before it plays each event.
    fn pause_for_questions(&self, state: &mut InputState) {
        let window = self
            .view
            .lock()
            .map(|v| v.question_on_screen)
            // A poisoned view pauses rather than plays.
            .unwrap_or(true);
        state.host.set_cast_prompt_open(state.cast_prompt || window);
    }

    /// After every host call: grant when the session became active, end
    /// everything when it is over, and show what is true now.
    fn reconcile(&self, state: &mut InputState) {
        let now = state.host.state();
        let over = matches!(now, SessionState::Idle | SessionState::Ended(_));
        if let Some(owner) = state.owner.as_mut() {
            if matches!(now, SessionState::Active | SessionState::Suspended(_)) && !owner.granted {
                owner.granted = true;
                // Made here if the offer (and its accept rule) comes later.
                let flag = state.flags.entry(owner.connection).or_default();
                flag.store(true, Ordering::SeqCst);
                info!(connection = %owner.connection, "Touch control started");
                answer(&owner.reply, INPUT_CHANNEL_LABEL, AbilityAction::Grant);
            }
        }
        if over {
            if let Some(owner) = state.owner.take() {
                if let Some(flag) = state.flags.get(&owner.connection) {
                    flag.store(false, Ordering::SeqCst);
                }
                // The releases are queued already; dropping the queue lets
                // the worker play them, then close the backend.
                self.queue.set(None);
                let action = if owner.granted {
                    AbilityAction::Stop
                } else {
                    AbilityAction::Deny {
                        reason: AbilityDenyReason::Other,
                    }
                };
                if owner.granted || !owner.answered {
                    answer(&owner.reply, INPUT_CHANNEL_LABEL, action);
                }
                let note = state.host.last_end().map(|(_, why)| {
                    info!(?why, "Touch control ended");
                    if state.host.release_failed() {
                        "Touch control ended. A key may still be held: press and release it."
                    } else {
                        "Touch control ended."
                    }
                });
                clear_ask(&self.view, owner.connection, Ability::Input);
                edit_view(&self.view, |view| {
                    view.input = None;
                    if owner.granted {
                        view.note = note.map(str::to_string);
                    }
                });
                // Last: the channel's task may be the caller.
                drop(owner.channel);
            }
            return;
        }
        let shown = state
            .owner
            .as_ref()
            .zip(state.host.indicator())
            .map(|(owner, indicator)| InputShown {
                connection: owner.connection,
                text: indicator.text(),
                paused: indicator.is_paused(),
                hint: indicator.take_back_hint(),
                drawn: owner.drawn,
            });
        edit_view(&self.view, |view| view.input = shown);
    }
}

/// Everything the session loop holds for touch control.
pub(super) struct InputHub {
    pub(super) shared: Arc<InputShared>,
    pub(super) backend: Backend,
}

impl InputHub {
    pub(super) fn new(rules: Arc<files::Rules>, view: SharedPhoneView) -> Self {
        let queue = Queue::default();
        Self {
            shared: Arc::new(InputShared {
                state: Mutex::new(InputState {
                    host: InputHost::new(queue.clone(), InputConfig::default()),
                    owner: None,
                    flags: HashMap::new(),
                    next_token: 0,
                    cast_prompt: false,
                }),
                rules,
                view,
                queue,
                started: Instant::now(),
            }),
            backend: Backend::system(),
        }
    }

    /// The accept rule's flag of `connection` for `input`.
    pub(super) fn flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        self.shared
            .state
            .lock()
            .map(|mut s| Arc::clone(s.flags.entry(connection).or_default()))
            .unwrap_or_default()
    }

    /// An `input` ability message from an approved session.
    pub(super) fn on_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        action: AbilityAction,
        room_mode: bool,
        via_internet: bool,
    ) {
        let deny = |reason| answer(reply, INPUT_CHANNEL_LABEL, AbilityAction::Deny { reason });
        match action {
            AbilityAction::Request => {
                // A shared board is not handed to a guest's phone; and a
                // system with no injector says so.
                if room_mode || !self.backend.available() {
                    deny(AbilityDenyReason::Unsupported);
                    // Without the permission of macOS the person at this
                    // computer is told what to do, as the log is.
                    #[cfg(all(target_os = "macos", not(test)))]
                    static NOTE_SHOWN: AtomicBool = AtomicBool::new(false);
                    #[cfg(all(target_os = "macos", not(test)))]
                    if !room_mode
                        && !openplay_abilities::platform::accessibility_allowed()
                        // Once: a device may ask again and again, and the
                        // person must be able to put the note away.
                        && !NOTE_SHOWN.swap(true, Ordering::Relaxed)
                    {
                        edit_view(&self.shared.view, |view| {
                            view.note = Some(
                                "A device asked to control this computer, but macOS does not \
                                 let OpenPlay do that yet. Allow OpenPlay in System Settings, \
                                 Privacy & Security, Accessibility, then start it again."
                                    .to_string(),
                            );
                        });
                    }
                    return;
                }
                let key = grant_key(connection);
                let asked = self.shared.with(|state, abilities, now| {
                    if state.owner.is_some() {
                        return Err(InputError::Busy);
                    }
                    state.next_token += 1;
                    let token = SessionToken::new(state.next_token);
                    let ticket =
                        state
                            .host
                            .request(abilities, &key, name, token, Scope::Session, now)?;
                    state.owner = Some(Owner {
                        connection,
                        token,
                        epoch: ticket.epoch,
                        device: key.clone(),
                        reply: reply.clone(),
                        granted: false,
                        answered: false,
                        drawn: false,
                        channel: None,
                    });
                    Ok(ticket.prompt)
                });
                match asked {
                    Some(Ok(prompt)) => {
                        info!(%connection, "Sender asks for touch control; asking the user");
                        edit_view(&self.shared.view, |view| {
                            view.ask = Some(PhoneAsk {
                                connection,
                                sender_name: name.to_string(),
                                prompt,
                                ability: Ability::Input,
                                device: None,
                                via_internet,
                            });
                        });
                    }
                    Some(Err(InputError::Busy | InputError::Cooldown)) => {
                        deny(AbilityDenyReason::Busy)
                    }
                    _ => deny(AbilityDenyReason::Other),
                }
            }
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped touch control");
                self.shared.with(|state, abilities, now| {
                    if state
                        .owner
                        .as_ref()
                        .is_some_and(|o| o.connection == connection)
                    {
                        let device = grant_key(connection);
                        now_or_never(state.host.revoke(abilities, &device, now));
                    }
                });
            }
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    /// The person answered "Let this device control this computer?".
    pub(super) fn decide(&mut self, connection: ConnectionId, prompt: PromptId, allow: bool) {
        if !take_ask(&self.shared.view, connection, Ability::Input, prompt) {
            return;
        }
        let started = self.shared.with(|state, abilities, now| {
            let owner = state.owner.as_ref()?;
            if owner.connection != connection {
                return None;
            }
            let (token, epoch) = (owner.token, owner.epoch);
            let decision = now_or_never(state.host.decide(abilities, prompt, allow, now))?;
            match decision {
                openplay_abilities::input::InputDecision::Allowed => Some((token, epoch)),
                openplay_abilities::input::InputDecision::Denied => {
                    if let Some(owner) = state.owner.as_mut() {
                        owner.answered = true;
                        info!(%connection, "User did not allow touch control");
                        answer(
                            &owner.reply,
                            INPUT_CHANNEL_LABEL,
                            AbilityAction::Deny {
                                reason: AbilityDenyReason::Denied,
                            },
                        );
                    }
                    None
                }
                openplay_abilities::input::InputDecision::Stale => None,
            }
        });
        let Some(Some((token, epoch))) = started else {
            return;
        };
        info!(%connection, "User allowed touch control; starting the input backend");
        let (events_tx, events) = mpsc::unbounded_channel();
        self.shared.queue.set(Some(events_tx));
        let shared = Arc::clone(&self.shared);
        let backend = self.backend.clone();
        tokio::spawn(async move {
            let (started_tx, started_rx) = oneshot::channel();
            let on_fail = Arc::clone(&shared);
            tokio::spawn(run_backend(backend, events, started_tx, move || {
                warn!("The input backend failed; ending touch control");
                on_fail.with(|state, abilities, now| {
                    if let Some(owner) = state.owner.as_ref().filter(|o| o.token == token) {
                        let device = owner.device.clone();
                        now_or_never(state.host.revoke(abilities, &device, now));
                    }
                });
            }));
            let result = started_rx
                .await
                .unwrap_or_else(|_| Err(ServiceError::Failed("backend gone".to_string())));
            if result.is_err() {
                info!("The input backend did not start; touch control is not started");
            }
            shared.with(|state, abilities, now| {
                now_or_never(
                    state
                        .host
                        .backend_result(abilities, token, epoch, result, now),
                );
            });
        });
    }

    /// The window drew the indicator of `connection`.
    pub(super) fn drawn(&mut self, connection: ConnectionId) {
        self.shared.with(|state, abilities, now| {
            let Some(owner) = state.owner.as_mut().filter(|o| o.connection == connection) else {
                return;
            };
            owner.drawn = true;
            let (token, epoch) = (owner.token, owner.epoch);
            now_or_never(
                state
                    .host
                    .indicator_result(abilities, token, epoch, true, now),
            );
        });
    }

    /// Stop pressed here: control comes back at once, everything is
    /// released, the device is told.
    pub(super) fn take_back(&mut self, connection: ConnectionId) {
        self.shared.with(|state, abilities, now| {
            if state
                .owner
                .as_ref()
                .is_some_and(|o| o.connection == connection)
            {
                info!(%connection, "User took control back");
                now_or_never(state.host.take_back(abilities, now));
            }
        });
    }

    /// A data channel labelled `input`, let through by the accept rule.
    pub(super) fn on_channel(&mut self, connection: ConnectionId, opened: OpenedChannel) {
        let (channel, events) = opened;
        let (stop_tx, stop) = mpsc::unbounded_channel();
        let admitted = self.shared.with(|state, _, _| {
            let live = matches!(
                state.host.state(),
                SessionState::Active | SessionState::Suspended(_)
            );
            let owner = state
                .owner
                .as_mut()
                .filter(|o| o.connection == connection)?;
            // One channel per session; and only once the session is live.
            if !live || owner.channel.as_ref().is_some_and(|c| !c.is_closed()) {
                return None;
            }
            owner.channel = Some(stop_tx);
            Some((owner.token, owner.epoch))
        });
        let Some(Some((token, epoch))) = admitted else {
            channel.close();
            return;
        };
        let task = InputTask {
            shared: Arc::clone(&self.shared),
            token,
            epoch,
        };
        let closer = channel.clone();
        tokio::spawn(task.run(events, stop, move || closer.close()));
    }

    /// On the liveness tick: the cast prompt, and the host's timers.
    pub(super) fn sync(&mut self, cast_prompt: bool) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.cast_prompt = cast_prompt;
        }
        self.shared.with(|state, abilities, now| {
            now_or_never(state.host.tick(abilities, now));
        });
    }

    /// The session of `connection` is over.
    pub(super) fn end(&mut self, connection: ConnectionId) {
        self.shared.with(|state, abilities, now| {
            if let Some(token) = state
                .owner
                .as_ref()
                .filter(|o| o.connection == connection)
                .map(|o| o.token)
            {
                now_or_never(state.host.disconnected(abilities, token, now));
            }
            if let Some(flag) = state.flags.remove(&connection) {
                flag.store(false, Ordering::SeqCst);
            }
        });
    }
}

/// How an `input` channel came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// The session ended here; the host has already released everything.
    StoppedHere,
    ClosedByPeer,
    BrokeTheRules,
}

/// One `input` channel, from when it opens until it closes.
pub(super) struct InputTask {
    pub(super) shared: Arc<InputShared>,
    pub(super) token: SessionToken,
    pub(super) epoch: Epoch,
}

impl InputTask {
    pub(super) async fn run<F: Frames>(
        self,
        mut frames: F,
        mut stop: mpsc::UnboundedReceiver<()>,
        close: impl Fn(),
    ) {
        let (token, epoch) = (self.token, self.epoch);
        let mut reader = InputReader::new(self.shared.now());
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        info!("Touch control channel open");
        // The last reason an event was not played, logged when it changes.
        let mut dropped = None;
        let mut refused = false;
        let ended = loop {
            tokio::select! {
                // A stop is seen before frames that already wait.
                biased;
                _ = stop.recv() => break Ended::StoppedHere,
                frame = frames.next() => {
                    let Some(frame) = frame else { break Ended::ClosedByPeer };
                    let Ok(message) = reader.read(&frame, self.shared.now()) else {
                        break Ended::BrokeTheRules;
                    };
                    self.shared.with(|state, abilities, now| match message {
                        InputMessage::Event(event) => {
                            let outcome = now_or_never(
                                state.host.handle_event(abilities, token, epoch, event, now),
                            );
                            if let Some(Outcome::Dropped(why)) = outcome {
                                if dropped.replace(why) != Some(why) {
                                    info!(?why, "Touch control event not played");
                                }
                            }
                            if matches!(outcome, Some(Outcome::Rejected(_))) && !refused {
                                refused = true;
                                info!("Touch control event refused by the limits");
                            }
                        }
                        InputMessage::Heartbeat => state.host.heartbeat(token, epoch, now),
                        InputMessage::ReleaseAll => {
                            now_or_never(state.host.release_all(abilities, token, epoch, now));
                        }
                    });
                }
                _ = tick.tick() => {
                    self.shared.with(|state, abilities, now| {
                        now_or_never(state.host.tick(abilities, now));
                    });
                }
            }
        };
        if ended != Ended::ClosedByPeer {
            close();
        }
        match ended {
            Ended::StoppedHere => {}
            Ended::ClosedByPeer => {
                self.shared.with(|state, abilities, now| {
                    now_or_never(state.host.disconnected(abilities, token, now));
                });
            }
            Ended::BrokeTheRules => {
                info!("The sender broke the input rules; closing the channel");
                self.shared.with(|state, abilities, now| {
                    if let Some(owner) = state.owner.as_ref().filter(|o| o.token == token) {
                        let device = owner.device.clone();
                        now_or_never(state.host.revoke(abilities, &device, now));
                    }
                });
            }
        }
    }
}
