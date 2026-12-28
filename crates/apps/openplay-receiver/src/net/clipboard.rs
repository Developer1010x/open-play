//! Shared Clipboard, receiving side of the cast: the question "share
//! clipboards with this device?", the `clipboard` data channel, and text
//! going both ways over it.
//!
//! Like files (`files.rs`), nothing here lets a sender in: a device reaches
//! this only over the session it was approved for with Allow and the code.
//! Then a person here must say yes once more, for this cast only, before the
//! device's `clipboard` channel is kept.
//!
//! This build works **on demand**: text leaves this machine only when its
//! user presses "Send clipboard" in the window, and the window is what reads
//! the clipboard then. Text from the other device is handed to the window,
//! which writes it to the clipboard and says so.
//!
//! What is not here: watching the clipboard (the automatic mode), and the
//! mark a password manager puts on a secret. The window can read only the
//! text of the clipboard, so that mark is not seen; see `docs` for #97.
//!
//! No clipboard text is logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use openplay_abilities::clipboard::{
    Arrived, ClipboardItem, ClipboardLink, ClipboardMode, Refused, CLIPBOARD_CHANNEL_LABEL,
};
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{Channel, Flush, Outbox};
use openplay_abilities::{Abilities, Ability, Outcome, PromptId, RequestError, Scope};
use openplay_pipeline::OpenedChannel;
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage};

use super::files::{Frames, MAX_WITHDRAWN_QUESTIONS};
use super::*;

/// What the window shows about the clipboard.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ClipboardView {
    /// A device asks to share clipboards during this cast.
    pub ask: Option<ClipboardAsk>,
    /// The devices clipboards are shared with now.
    pub shared: Vec<ClipboardPeer>,
    /// Text that arrived and waits for the window to put it on the
    /// clipboard. The window takes it out.
    pub arrived: Option<ArrivedText>,
    /// The last thing worth telling the person, in one sentence.
    pub note: Option<String>,
}

// By hand: `arrived` holds clipboard text.
impl std::fmt::Debug for ClipboardView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardView")
            .field("ask", &self.ask)
            .field("shared", &self.shared.len())
            .field("arrived", &self.arrived.is_some())
            .finish()
    }
}

/// "Share clipboards with this device?"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardAsk {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The answer must name this question.
    pub prompt: PromptId,
    /// The cast came through a relay, so text may cross the internet.
    pub via_internet: bool,
}

/// One device clipboards are shared with, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPeer {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The `clipboard` channel is open. Before that Allow was pressed and
    /// nothing can cross yet, but Stop must already be there.
    pub connected: bool,
}

/// Text from a device, waiting for the window to put it on the clipboard.
#[derive(Clone, PartialEq, Eq)]
pub struct ArrivedText {
    /// Whose text it is, so that stopping one device does not drop text
    /// that waits from another.
    pub connection: ConnectionId,
    pub sender_name: String,
    pub text: String,
    /// When it arrived, so that text which waited too long is not put on a
    /// clipboard the person has used since.
    pub at: std::time::Instant,
}

pub type SharedClipboardView = Arc<Mutex<ClipboardView>>;

/// What the session loop tells the task of one `clipboard` channel.
pub(super) enum ClipboardCommand {
    /// The person pressed "Send clipboard"; this is the text the window read.
    Send(String),
}

#[derive(Default)]
pub(super) struct ClipboardLinkState {
    /// Read by the data channel accept rule, on a GStreamer thread. The
    /// channel's task clears it when the channel ends.
    pub(super) allowed: Arc<AtomicBool>,
    /// A no stands for the rest of the cast. Set by a person's Deny, and by
    /// the channel's task when the device broke the rules.
    denied: Arc<AtomicBool>,
    prompt: Option<PromptId>,
    /// Questions the device took back before a person answered.
    withdrawn: u32,
    task: Option<mpsc::UnboundedSender<ClipboardCommand>>,
    /// How many `clipboard` channels this connection has opened.
    opens: u32,
}

/// What to do with a new `clipboard` channel.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    Keep,
    /// One is open already. A second one beside a running task would be a
    /// channel the window shows no line and no Stop for.
    Second,
    /// Over [`MAX_CHANNELS_PER_CAST`]: sharing stops, and the device is not
    /// asked about again.
    TooMany,
}

impl ClipboardLinkState {
    fn admit(&mut self) -> Admit {
        if self.task.as_ref().is_some_and(|task| !task.is_closed()) {
            return Admit::Second;
        }
        self.opens += 1;
        if self.opens > MAX_CHANNELS_PER_CAST {
            self.denied.store(true, Ordering::SeqCst);
            return Admit::TooMany;
        }
        Admit::Keep
    }
}

/// The most `clipboard` channels one connection may open in a cast. Each one
/// needs a person's Allow first, so an honest device comes nowhere near.
const MAX_CHANNELS_PER_CAST: u32 = 20;

/// Whole items in a row that no honest device sends (not text, not UTF-8,
/// too large, empty, with control characters: its own rules refuse those before sending) before the
/// channel is closed and the device is not asked about again.
const MAX_BAD_ITEMS_IN_A_ROW: u32 = 3;

/// Whole items in a row that were refused for a reason an honest device can
/// run into (too many in a short time, when a stalled network delivers them
/// together; or sharing was just stopped) before the channel is closed. The
/// device may ask again.
const MAX_REFUSALS_IN_A_ROW: u32 = 20;

/// Everything the session loop holds for Shared Clipboard.
#[derive(Default)]
pub(super) struct ClipboardHub {
    pub(super) view: SharedClipboardView,
    pub(super) links: HashMap<ConnectionId, ClipboardLinkState>,
}

fn grant_key(connection: ConnectionId) -> String {
    connection.to_string()
}

fn answer(reply: &ConnectionHandle, action: AbilityAction) {
    reply.send(SignalingMessage::Ability(AbilityMessage::new(
        CLIPBOARD_CHANNEL_LABEL,
        action,
    )));
}

fn edit_view(view: &SharedClipboardView, edit: impl FnOnce(&mut ClipboardView)) {
    match view.lock() {
        Ok(mut guard) => edit(&mut guard),
        Err(e) => warn!("Clipboard view lock poisoned, dropping update: {e}"),
    }
}

impl SessionLoop {
    /// An ability message of kind `clipboard` from an approved session.
    pub(super) fn handle_clipboard_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        action: AbilityAction,
    ) {
        match action {
            AbilityAction::Request => self.clipboard_requested(connection, reply, name),
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped sharing clipboards");
                if let Some(link) = self.clipboard.links.get_mut(&connection) {
                    if link.prompt.is_some() {
                        link.withdrawn += 1;
                        if link.withdrawn >= MAX_WITHDRAWN_QUESTIONS {
                            link.denied.store(true, Ordering::SeqCst);
                        }
                    }
                }
                self.stop_clipboard(connection);
            }
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    fn clipboard_requested(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
    ) {
        let deny = |reason| answer(reply, AbilityAction::Deny { reason });
        // A shared board: text would stay on its clipboard for the next guest.
        if self.config.room_mode {
            debug!(%connection, "Clipboard asked for in room mode; not supported");
            deny(AbilityDenyReason::Unsupported);
            return;
        }
        if self
            .clipboard
            .links
            .get(&connection)
            .is_some_and(|link| link.denied.load(Ordering::SeqCst))
        {
            deny(AbilityDenyReason::Denied);
            return;
        }
        let Ok(mut abilities) = self.files.rules.abilities.lock() else {
            deny(AbilityDenyReason::Other);
            return;
        };
        // Per session only: the Clipboard ability never allows "always".
        let asked = abilities
            .request(
                &grant_key(connection),
                name,
                Ability::Clipboard,
                Scope::Session,
            )
            .map(|prompt| prompt.id());
        drop(abilities);
        match asked {
            Ok(prompt) => {
                info!(%connection, "Sender asks to share clipboards; asking the user");
                let via_internet = self
                    .active
                    .iter()
                    .any(|a| a.connection == connection && a.via_relay);
                self.clipboard.links.entry(connection).or_default().prompt = Some(prompt);
                edit_view(&self.clipboard.view, |view| {
                    view.ask = Some(ClipboardAsk {
                        connection,
                        sender_name: name.to_string(),
                        prompt,
                        via_internet,
                    });
                });
            }
            Err(RequestError::AlreadyGranted) => answer(reply, AbilityAction::Grant),
            // Another question is on screen (files or clipboard, any device),
            // or its own, asked twice.
            Err(RequestError::Busy) => {
                let own = self
                    .clipboard
                    .links
                    .get(&connection)
                    .is_some_and(|link| link.prompt.is_some());
                if !own {
                    deny(AbilityDenyReason::Busy);
                }
            }
            Err(_) => deny(AbilityDenyReason::Other),
        }
    }

    /// The person answered "Share clipboards with this device?".
    pub(super) fn handle_clipboard_decision(
        &mut self,
        connection: ConnectionId,
        prompt: PromptId,
        allow: bool,
    ) {
        let open = self
            .clipboard
            .links
            .get_mut(&connection)
            .filter(|link| link.prompt == Some(prompt));
        let Some(link) = open else {
            debug!(%connection, "Clipboard answer for a question that is no longer open");
            return;
        };
        link.prompt = None;
        edit_view(&self.clipboard.view, |view| {
            if view
                .ask
                .as_ref()
                .is_some_and(|a| a.connection == connection)
            {
                view.ask = None;
            }
        });
        let outcome = match self.files.rules.abilities.lock() {
            Ok(mut abilities) => abilities.decide(prompt, allow),
            Err(_) => Outcome::Stale,
        };
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            return;
        };
        match outcome {
            Outcome::Granted(_) => {
                info!(sender = %active.display_name, "User allowed sharing clipboards with this device");
                if let Some(link) = self.clipboard.links.get(&connection) {
                    link.allowed.store(true, Ordering::SeqCst);
                }
                // From now on the person can see it and stop it, even before
                // the sender opens its channel.
                let name = active.display_name.clone();
                edit_view(&self.clipboard.view, |view| {
                    view.shared.retain(|p| p.connection != connection);
                    view.shared.push(ClipboardPeer {
                        connection,
                        sender_name: name,
                        connected: false,
                    });
                });
                answer(&active.reply, AbilityAction::Grant);
            }
            Outcome::Denied { .. } => {
                if let Some(link) = self.clipboard.links.get(&connection) {
                    link.denied.store(true, Ordering::SeqCst);
                }
                info!(sender = %active.display_name, "User did not allow sharing clipboards");
                answer(
                    &active.reply,
                    AbilityAction::Deny {
                        reason: AbilityDenyReason::Denied,
                    },
                );
            }
            Outcome::Stale => answer(
                &active.reply,
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Other,
                },
            ),
        }
    }

    /// The flag the accept rule of `connection` reads for `clipboard`.
    pub(super) fn clipboard_allowed_flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        Arc::clone(&self.clipboard.links.entry(connection).or_default().allowed)
    }

    /// The sender's `clipboard` channel, let through by the accept rule.
    pub(super) fn handle_clipboard_channel(
        &mut self,
        connection: ConnectionId,
        opened: OpenedChannel,
    ) {
        let (channel, events) = opened;
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            channel.close();
            return;
        };
        let granted = self.files.rules.abilities.lock().is_ok_and(|abilities| {
            abilities.is_granted(&grant_key(connection), Ability::Clipboard)
        });
        if !granted {
            channel.close();
            return;
        }
        let link = self.clipboard.links.entry(connection).or_default();
        match link.admit() {
            Admit::Keep => {}
            Admit::Second => {
                warn!(%connection, "A second clipboard channel was opened; closing it");
                channel.close();
                return;
            }
            Admit::TooMany => {
                warn!(%connection, "Too many clipboard channels in one cast; sharing is stopped");
                channel.close();
                self.stop_clipboard_and_tell(connection);
                return;
            }
        }
        let (commands_tx, commands) = mpsc::unbounded_channel();
        link.task = Some(commands_tx);
        let (allowed, denied) = (Arc::clone(&link.allowed), Arc::clone(&link.denied));
        let name = active.display_name.clone();
        edit_view(&self.clipboard.view, |view| {
            view.shared.retain(|p| p.connection != connection);
            view.shared.push(ClipboardPeer {
                connection,
                sender_name: name.clone(),
                connected: true,
            });
        });
        let job = ClipboardTask {
            connection,
            sender_name: name,
            rules: Arc::clone(&self.files.rules),
            view: Arc::clone(&self.clipboard.view),
            started: Instant::now(),
            allowed,
            denied,
            tell: Some(active.reply.clone()),
        };
        let closer = channel.clone();
        tokio::spawn(job.run(channel, events, commands, move || closer.close()));
    }

    /// The window read the clipboard after "Send clipboard" was pressed.
    pub(super) fn handle_clipboard_send(&mut self, connection: ConnectionId, text: String) {
        let sent = self
            .clipboard
            .links
            .get(&connection)
            .and_then(|link| link.task.as_ref())
            .is_some_and(|task| task.send(ClipboardCommand::Send(text)).is_ok());
        if !sent {
            debug!(%connection, "Clipboard text for a device that is no longer sharing");
        }
    }

    /// Stop sharing clipboards with this device. Its cast carries on.
    pub(super) fn stop_clipboard(&mut self, connection: ConnectionId) {
        if let Some(link) = self.clipboard.links.get_mut(&connection) {
            link.allowed.store(false, Ordering::SeqCst);
            link.prompt = None;
            // Dropping the queue ends the task, which closes the channel.
            link.task = None;
        }
        if let Ok(mut abilities) = self.files.rules.abilities.lock() {
            abilities.stop(&grant_key(connection), Ability::Clipboard);
            // Its open question, if it is the clipboard one.
            if abilities.prompt().is_some_and(|p| {
                p.device_id() == grant_key(connection) && p.ability() == Ability::Clipboard
            }) {
                abilities.withdraw(&grant_key(connection));
            }
        }
        edit_view(&self.clipboard.view, |view| {
            if view
                .ask
                .as_ref()
                .is_some_and(|a| a.connection == connection)
            {
                view.ask = None;
            }
            view.shared.retain(|p| p.connection != connection);
            // Text of that device that nobody has put on the clipboard yet
            // is not put there after its sharing was stopped. Text that
            // waits from another device is not touched.
            if view
                .arrived
                .as_ref()
                .is_some_and(|text| text.connection == connection)
            {
                view.arrived = None;
            }
        });
    }

    /// Stop pressed on this device: the same, and the sender is told.
    pub(super) fn stop_clipboard_and_tell(&mut self, connection: ConnectionId) {
        self.stop_clipboard(connection);
        if let Some(active) = self.active.iter().find(|a| a.connection == connection) {
            answer(&active.reply, AbilityAction::Stop);
        }
    }

    /// The session of `connection` is over.
    pub(super) fn end_clipboard(&mut self, connection: ConnectionId) {
        self.stop_clipboard(connection);
        self.clipboard.links.remove(&connection);
    }
}

/// One `clipboard` channel, from when it opens until it closes.
pub(super) struct ClipboardTask {
    pub(super) connection: ConnectionId,
    pub(super) sender_name: String,
    pub(super) rules: Arc<files::Rules>,
    pub(super) view: SharedClipboardView,
    pub(super) started: Instant,
    /// The accept rule's flag of this connection.
    pub(super) allowed: Arc<AtomicBool>,
    /// Set here when the device broke the rules: it is not asked about again.
    pub(super) denied: Arc<AtomicBool>,
    /// Where to tell the sender that sharing stopped. `None` in tests.
    pub(super) tell: Option<ConnectionHandle>,
}

/// How a `clipboard` channel came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// Stop on this device, or the session ended. The session loop has
    /// already taken the permission away and told the sender.
    StoppedHere,
    /// The other device closed the channel.
    ClosedByPeer,
    /// The other device did not keep to the protocol, or sent item after
    /// item that no honest device sends.
    BrokeTheRules,
    /// Too many items in a row had to be refused for a reason an honest
    /// device can run into. The channel is closed; it may ask again.
    TooManyRefused,
}

impl ClipboardTask {
    fn now(&self) -> Millis {
        Millis(self.started.elapsed().as_millis() as u64)
    }

    /// The grants as they are now, with their lock held only for the copy.
    fn grants(&self) -> Option<Abilities> {
        self.rules.abilities.lock().ok().map(|a| a.clone())
    }

    /// Whether this connection may share clipboards right now: the flag the
    /// accept rule reads, and the grant itself.
    fn still_shared(&self) -> bool {
        self.allowed.load(Ordering::SeqCst)
            && self.rules.abilities.lock().is_ok_and(|abilities| {
                abilities.is_granted(&grant_key(self.connection), Ability::Clipboard)
            })
    }

    fn note(&self, text: &str) {
        edit_view(&self.view, |view| view.note = Some(text.to_string()));
    }

    pub(super) async fn run<C, F>(
        self,
        channel: C,
        mut frames: F,
        mut commands: mpsc::UnboundedReceiver<ClipboardCommand>,
        close: impl Fn(),
    ) where
        C: Channel,
        F: Frames,
    {
        let key = grant_key(self.connection);
        // On demand: nothing leaves unless "Send clipboard" was pressed.
        let mut link = ClipboardLink::new(&key, ClipboardMode::OnDemand);
        let mut outbox = Outbox::new();
        let mut retry = tokio::time::interval(std::time::Duration::from_millis(100));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The grants as they were when the current item began. They are read
        // once per item, not once per frame: the lock is shared with the
        // session loop and with Quick Send.
        let mut grants = self.grants();
        let (mut bad_in_a_row, mut refused_in_a_row) = (0, 0);

        let ended = loop {
            tokio::select! {
                // In this order: a Stop must be seen before frames that are
                // already waiting, or an item could still be finished after
                // sharing was stopped.
                biased;
                command = commands.recv() => match command {
                    Some(ClipboardCommand::Send(text)) => {
                        let sent = match self.grants() {
                            Some(grants) => {
                                link.send_now(&grants, &ClipboardItem::text(&text), self.now())
                            }
                            None => Err(Refused::NotAllowed),
                        };
                        match sent {
                            Ok(frames) => {
                                info!("Sending clipboard text");
                                outbox.queue(frames);
                                self.note(&format!("Sending the clipboard to {}.", self.sender_name));
                            }
                            Err(why) => self.note(refusal_text(why)),
                        }
                    }
                    // Stop for this device, or its session ended.
                    None => break Ended::StoppedHere,
                },
                frame = frames.next() => {
                    let Some(frame) = frame else { break Ended::ClosedByPeer };
                    if frame.first() == Some(&START_FRAME) {
                        grants = self.grants();
                    }
                    let Some(now_grants) = &grants else { break Ended::BrokeTheRules };
                    match link.on_frame(now_grants, &frame, self.now()) {
                        Arrived::Nothing => {}
                        Arrived::Text(text) => {
                            (bad_in_a_row, refused_in_a_row) = (0, 0);
                            // The item was checked against the grants as they
                            // were when it began. Sharing may have been
                            // stopped since: look once more, now, before the
                            // text is handed to the window.
                            if !self.still_shared() {
                                debug!("Clipboard text arrived after sharing stopped; dropped");
                                continue;
                            }
                            info!("Clipboard text arrived");
                            edit_view(&self.view, |view| {
                                // Once more under the view's lock: a Stop
                                // clears the flag before it takes this lock
                                // to drop waiting text, so whichever comes
                                // first, no text is left after a Stop.
                                if !self.allowed.load(Ordering::SeqCst) {
                                    return;
                                }
                                view.arrived = Some(ArrivedText { at: std::time::Instant::now(),
                                    connection: self.connection,
                                    sender_name: self.sender_name.clone(),
                                    text,
                                });
                            });
                        }
                        Arrived::Refused(why) => {
                            debug!(?why, "Clipboard text arrived and was not accepted");
                            let bad = matches!(
                                why,
                                Refused::NotText
                                    | Refused::NotUtf8
                                    | Refused::TooLarge
                                    | Refused::Empty
                                    | Refused::ControlCharacters
                            );
                            if bad {
                                bad_in_a_row += 1;
                            }
                            refused_in_a_row += 1;
                            if bad_in_a_row >= MAX_BAD_ITEMS_IN_A_ROW {
                                info!("The sender keeps sending what is not text; closing the channel");
                                break Ended::BrokeTheRules;
                            }
                            if refused_in_a_row >= MAX_REFUSALS_IN_A_ROW {
                                info!("Too many refused clipboard items; closing the channel");
                                break Ended::TooManyRefused;
                            }
                        }
                        Arrived::CloseChannel => {
                            info!("The sender broke the clipboard rules; closing the channel");
                            break Ended::BrokeTheRules;
                        }
                    }
                }
                _ = retry.tick(), if !outbox.is_empty() => {}
            }
            if outbox.flush(&channel) == Flush::Closed {
                break Ended::ClosedByPeer;
            }
        };

        link.end_session();
        if ended != Ended::ClosedByPeer {
            close();
        }
        // Sharing is an open channel. When the channel ends in any way the
        // session loop did not start, the permission ends with it, so the
        // device cannot open a new channel that no line on screen shows. It
        // may ask again, which puts the question to a person again; not
        // after it broke the rules.
        if ended != Ended::StoppedHere {
            self.allowed.store(false, Ordering::SeqCst);
            if ended == Ended::BrokeTheRules {
                self.denied.store(true, Ordering::SeqCst);
            }
            if let Ok(mut abilities) = self.rules.abilities.lock() {
                abilities.stop(&key, Ability::Clipboard);
            }
            if let Some(reply) = &self.tell {
                answer(reply, AbilityAction::Stop);
            }
            self.note(&format!(
                "Clipboards are no longer shared with {}.",
                self.sender_name
            ));
        }
        edit_view(&self.view, |view| {
            // Only this channel's own (connected) row: a person may already have
            // allowed the device again, which adds a new, unconnected row.
            view.shared
                .retain(|p| p.connection != self.connection || !p.connected);
        });
    }
}

/// The first byte of a frame that starts an item (`clipboard/link.rs`).
const START_FRAME: u8 = 0x01;

/// Why the text was not sent, for the person. Never the text.
fn refusal_text(why: Refused) -> &'static str {
    match why {
        Refused::Empty => "The clipboard has no text to send.",
        Refused::TooLarge => "The text on the clipboard is too long to send (64 KB at most).",
        Refused::NotText | Refused::NotUtf8 => "Only plain text can be sent.",
        Refused::ControlCharacters => {
            "The text has control characters that cannot be sent. Copy it as plain text."
        }
        Refused::Echo => "That text was just shared; it was not sent again.",
        Refused::RateLimited => "Too many sends in a short time. Wait a few seconds.",
        Refused::Sensitive => "That copy is marked as a secret and was not sent.",
        Refused::NotAllowed | Refused::Off | Refused::WaitingForRequest => {
            "Clipboards are no longer shared with that device."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_channel_at_a_time_and_a_limit_per_cast() {
        let mut link = ClipboardLinkState::default();
        assert_eq!(link.admit(), Admit::Keep);
        let (task, running) = mpsc::unbounded_channel();
        link.task = Some(task);
        assert_eq!(link.admit(), Admit::Second, "the first is still running");
        assert_eq!(link.opens, 1, "a refused second one is not counted");
        drop(running);
        for _ in 1..MAX_CHANNELS_PER_CAST {
            assert_eq!(link.admit(), Admit::Keep);
        }
        assert!(!link.denied.load(Ordering::SeqCst));
        assert_eq!(link.admit(), Admit::TooMany);
        assert!(link.denied.load(Ordering::SeqCst));
    }
}
