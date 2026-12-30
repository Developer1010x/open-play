//! Pick Up (#197), receiving side of the cast: the question "send web links
//! to and from this device?", the `link` data channel, and one link at a
//! time waiting for Open.
//!
//! Two yeses are needed before anything opens: Allow on the question, for
//! this cast only, and Open on that one link, whose host and whole text are
//! on screen. A link is checked before it is shown (`openplay_abilities`,
//! `link`), it is never opened or fetched ahead, and it is forgotten when it
//! is answered, when either side stops, when the channel closes and when the
//! session is over.
//!
//! There is one waiting link for the whole receiver, whoever sent it. A
//! second one is dropped, not queued.
//!
//! In room mode Pick Up is refused: a browser in front of the locked window
//! would be a way out of it.
//!
//! No link, host or part of one is logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use openplay_abilities::platform::{open_link_with, opened_text, OpenLink, SystemUrlOpener};
use openplay_abilities::quick_send::{Channel, Flush, Outbox};
use openplay_abilities::{
    Abilities, Ability, LinkAnswer, LinkArrival, LinkPipe, LinkPrompt, LinkPromptId, Outcome,
    PickUpLink, PromptId, RequestError, Scope, LINK_CHANNEL_LABEL, MAX_DISMISSED_LINKS_IN_A_ROW,
};
use openplay_pipeline::OpenedChannel;
use openplay_protocol::{AbilityAction, AbilityDenyReason};

use super::abilities::{
    answer, clear_ask, edit_view, grant_key, millis_since, LinkPeer, LinkShown, PhoneAsk,
    SharedPhoneView,
};
use super::files::{Frames, MAX_WITHDRAWN_QUESTIONS};
use super::*;

#[derive(Default)]
struct Link {
    /// The accept rule's flag, read on a GStreamer thread. The channel's task
    /// clears it when the channel ends.
    allowed: Arc<AtomicBool>,
    /// A no stands for the rest of the cast. Set by Deny, by Stop here, and
    /// by the channel's task when the device kept sending what is no link.
    denied: Arc<AtomicBool>,
    prompt: Option<PromptId>,
    /// Questions the device took back before a person answered.
    withdrawn: u32,
    /// Links a person dismissed since the last one that was opened.
    dismissed: u32,
    /// Links to send. Dropping it ends the channel's task, which closes the
    /// channel.
    task: Option<mpsc::UnboundedSender<PickUpLink>>,
    /// Ends that task without a close.
    abort: Option<tokio::task::AbortHandle>,
}

/// Everything the session loop holds for Pick Up.
pub(super) struct LinkHub {
    links: HashMap<ConnectionId, Link>,
    rules: Arc<files::Rules>,
    pub(super) view: SharedPhoneView,
    /// The one link that waits for a person. Locked before the grants and
    /// before the view, never after them.
    waiting: Arc<Mutex<LinkPrompt>>,
    /// How a link is opened. Replaced in tests.
    pub(super) open: OpenLink,
}

impl LinkHub {
    pub(super) fn new(rules: Arc<files::Rules>, view: SharedPhoneView) -> Self {
        Self {
            links: HashMap::new(),
            rules,
            view,
            waiting: Arc::default(),
            open: open_link_with(Arc::new(SystemUrlOpener)),
        }
    }

    pub(super) fn flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        Arc::clone(&self.links.entry(connection).or_default().allowed)
    }

    /// A `link` ability message from an approved session.
    pub(super) fn on_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        action: AbilityAction,
        room_mode: bool,
        via_internet: bool,
    ) {
        match action {
            AbilityAction::Request => {
                self.requested(connection, reply, name, room_mode, via_internet)
            }
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped Pick Up");
                if let Some(link) = self.links.get_mut(&connection) {
                    if link.prompt.is_some() {
                        link.withdrawn += 1;
                        if link.withdrawn >= MAX_WITHDRAWN_QUESTIONS {
                            link.denied.store(true, Ordering::SeqCst);
                        }
                    }
                }
                self.stop(connection);
            }
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    fn requested(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        room_mode: bool,
        via_internet: bool,
    ) {
        let deny = |reason| answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Deny { reason });
        if room_mode {
            deny(AbilityDenyReason::Unsupported);
            return;
        }
        let link = self.links.entry(connection).or_default();
        if link.denied.load(Ordering::SeqCst) {
            deny(AbilityDenyReason::Denied);
            return;
        }
        let Ok(mut abilities) = self.rules.abilities.lock() else {
            deny(AbilityDenyReason::Other);
            return;
        };
        let asked = abilities
            .request(&grant_key(connection), name, Ability::Link, Scope::Session)
            .map(|p| p.id());
        drop(abilities);
        match asked {
            Ok(prompt) => {
                info!(%connection, "Sender asks for Pick Up; asking the user");
                link.prompt = Some(prompt);
                edit_view(&self.view, |view| {
                    view.ask = Some(PhoneAsk {
                        connection,
                        sender_name: name.to_string(),
                        prompt,
                        ability: Ability::Link,
                        device: None,
                        via_internet,
                    });
                });
            }
            Err(RequestError::AlreadyGranted) => {
                answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Grant)
            }
            // Its own question, asked twice, waits on; any other is busy.
            Err(RequestError::Busy) if link.prompt.is_some() => {}
            Err(RequestError::Busy) => deny(AbilityDenyReason::Busy),
            Err(_) => deny(AbilityDenyReason::Other),
        }
    }

    /// The person answered "Send web links to and from this device?".
    pub(super) fn decide(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        prompt: PromptId,
        allow: bool,
        via_internet: bool,
    ) {
        let Some(link) = self
            .links
            .get_mut(&connection)
            .filter(|l| l.prompt == Some(prompt))
        else {
            return;
        };
        link.prompt = None;
        clear_ask(&self.view, connection, Ability::Link);
        let outcome = match self.rules.abilities.lock() {
            Ok(mut abilities) => abilities.decide(prompt, allow),
            Err(_) => Outcome::Stale,
        };
        let deny = |reason| answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Deny { reason });
        match outcome {
            Outcome::Granted(_) => {
                info!(%connection, "User allowed Pick Up with this device");
                link.allowed.store(true, Ordering::SeqCst);
                self.show_peer(connection, name, false, via_internet);
                answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Grant);
            }
            Outcome::Denied { .. } => {
                info!(%connection, "User did not allow Pick Up");
                link.denied.store(true, Ordering::SeqCst);
                deny(AbilityDenyReason::Denied);
            }
            Outcome::Stale => deny(AbilityDenyReason::Other),
        }
    }

    fn show_peer(&self, connection: ConnectionId, name: &str, connected: bool, via_internet: bool) {
        edit_view(&self.view, |view| {
            view.links.retain(|p| p.connection != connection);
            view.links.push(LinkPeer {
                connection,
                sender_name: name.to_string(),
                connected,
                via_internet,
            });
        });
    }

    /// A data channel labelled `link`, let through by the accept rule.
    pub(super) fn on_channel(
        &mut self,
        connection: ConnectionId,
        name: &str,
        reply: &ConnectionHandle,
        via_internet: bool,
        opened: OpenedChannel,
    ) {
        let (channel, events) = opened;
        let granted = self
            .rules
            .abilities
            .lock()
            .is_ok_and(|a| a.is_granted(&grant_key(connection), Ability::Link));
        let link = self.links.entry(connection).or_default();
        // One at a time: a second beside a running one would have no line and
        // no Stop on screen.
        let running = link.task.as_ref().is_some_and(|t| !t.is_closed());
        if !granted || !link.allowed.load(Ordering::SeqCst) || running {
            channel.close();
            return;
        }
        let (to_send, links) = mpsc::unbounded_channel();
        link.task = Some(to_send);
        let job = LinkTask {
            connection,
            via_internet,
            sender_name: name.to_string(),
            rules: Arc::clone(&self.rules),
            view: Arc::clone(&self.view),
            waiting: Arc::clone(&self.waiting),
            started: Instant::now(),
            allowed: Arc::clone(&link.allowed),
            denied: Arc::clone(&link.denied),
            tell: Some(reply.clone()),
        };
        edit_view(&self.view, |view| {
            for peer in view.links.iter_mut().filter(|p| p.connection == connection) {
                peer.connected = true;
            }
        });
        let closer = channel.clone();
        let task = tokio::spawn(job.run(channel, events, links, move || closer.close()));
        link.abort = Some(task.abort_handle());
    }

    /// "Send link" was pressed here.
    pub(super) fn send(&mut self, connection: ConnectionId, link: PickUpLink) {
        let sent = self
            .links
            .get(&connection)
            .and_then(|l| l.task.as_ref())
            .is_some_and(|task| task.send(link).is_ok());
        if !sent {
            debug!(%connection, "A link for a device that has no link channel");
        }
    }

    /// Open or Dismiss was pressed on the link named `id`. Only here is a
    /// link ever opened. True when the person has now dismissed so many of
    /// this device's links in a row that Pick Up must stop for it.
    pub(super) fn answer(
        &mut self,
        connection: ConnectionId,
        id: LinkPromptId,
        open: bool,
    ) -> bool {
        let Ok(mut waiting) = self.waiting.lock() else {
            return false;
        };
        let grants = self.rules.abilities.lock().ok().map(|a| a.clone());
        let Some(grants) = grants else { return false };
        let answered = waiting.answer(&grants, id, open);
        if answered == LinkAnswer::Stale {
            debug!(%connection, "Answer for a link that no longer waits");
            return false;
        }
        edit_view(&self.view, |view| view.link = None);
        drop(waiting);
        let dismissed = self.links.get_mut(&connection).map_or(0, |link| {
            link.dismissed = if open { 0 } else { link.dismissed + 1 };
            link.dismissed
        });
        let LinkAnswer::Open(link) = answered else {
            return dismissed >= MAX_DISMISSED_LINKS_IN_A_ROW;
        };
        info!(%connection, "Opening a link after Open was pressed");
        // The system may ask the person something first, so nobody waits here.
        let (opening, view) = ((self.open)(link), Arc::clone(&self.view));
        tokio::spawn(async move {
            let text = opened_text(&opening.await);
            edit_view(&view, |view| view.note = Some(text));
        });
        false
    }

    /// The grant goes, the channel closes, and its waiting link comes down.
    fn stop(&mut self, connection: ConnectionId) {
        if let Some(link) = self.links.get_mut(&connection) {
            link.allowed.store(false, Ordering::SeqCst);
            link.prompt = None;
            link.task = None;
        }
        if let Ok(mut abilities) = self.rules.abilities.lock() {
            let key = grant_key(connection);
            abilities.stop(&key, Ability::Link);
            if abilities
                .prompt()
                .is_some_and(|p| p.device_id() == key && p.ability() == Ability::Link)
            {
                abilities.withdraw(&key);
            }
        }
        clear_ask(&self.view, connection, Ability::Link);
        withdraw_link(&self.waiting, &self.view, connection);
        edit_view(&self.view, |view| {
            view.links.retain(|p| p.connection != connection);
        });
    }

    /// Stop pressed here: the device is told, and not asked about again this
    /// cast.
    pub(super) fn stop_here(&mut self, connection: ConnectionId, reply: Option<&ConnectionHandle>) {
        info!(%connection, "User stopped Pick Up");
        self.stop(connection);
        if let Some(link) = self.links.get(&connection) {
            link.denied.store(true, Ordering::SeqCst);
        }
        if let Some(reply) = reply {
            answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Stop);
        }
    }

    /// The session of `connection` is over. The channel is not closed here:
    /// the pipeline goes next and takes it along, and a close that runs while
    /// the connection is taken apart can crash GStreamer (`usrsctp`).
    pub(super) fn end(&mut self, connection: ConnectionId) {
        if let Some(task) = self.links.get(&connection).and_then(|l| l.abort.as_ref()) {
            task.abort();
        }
        self.stop(connection);
        self.links.remove(&connection);
    }
}

/// Takes `connection`'s waiting link away, from the rules and the screen.
/// Its grant must be gone already: a link that arrives after this is then
/// refused, and one that arrived before it is taken away here.
fn withdraw_link(waiting: &Mutex<LinkPrompt>, view: &SharedPhoneView, connection: ConnectionId) {
    let Ok(mut waiting) = waiting.lock() else {
        return;
    };
    waiting.end_session(&grant_key(connection));
    edit_view(view, |view| {
        view.link.take_if(|l| l.connection == connection);
    });
}

/// One `link` channel, from when it opens until it closes.
struct LinkTask {
    connection: ConnectionId,
    via_internet: bool,
    sender_name: String,
    rules: Arc<files::Rules>,
    view: SharedPhoneView,
    waiting: Arc<Mutex<LinkPrompt>>,
    started: Instant,
    allowed: Arc<AtomicBool>,
    denied: Arc<AtomicBool>,
    /// Where to tell the sender that Pick Up is off. `None` in tests.
    tell: Option<ConnectionHandle>,
}

/// How a `link` channel came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// Stop on this device, or the session ended: the hub has already taken
    /// everything away.
    StoppedHere,
    ClosedByPeer,
    /// The channel is closed for what came over it.
    Refused {
        ask_again: bool,
    },
}

impl LinkTask {
    fn grants(&self) -> Option<Abilities> {
        self.rules.abilities.lock().ok().map(|a| a.clone())
    }

    fn note(&self, text: String) {
        edit_view(&self.view, |view| view.note = Some(text));
    }

    /// One message from the device: at most, a link on the screen.
    fn arrived(&self, pipe: &mut LinkPipe, message: &[u8]) -> LinkArrival {
        let Ok(mut waiting) = self.waiting.lock() else {
            return LinkArrival::Dropped;
        };
        // Read under the lock `withdraw_link` takes, so that no link is put
        // up after a Stop.
        let Some(grants) = self.grants() else {
            return LinkArrival::Dropped;
        };
        let arrival = pipe.on_message(
            &mut waiting,
            &grants,
            &grant_key(self.connection),
            &self.sender_name,
            message,
            millis_since(self.started),
        );
        if let LinkArrival::Prompt(offer) = &arrival {
            edit_view(&self.view, |view| {
                view.link = Some(LinkShown {
                    connection: self.connection,
                    sender_name: self.sender_name.clone(),
                    via_internet: self.via_internet,
                    offer: offer.clone(),
                });
            });
        }
        arrival
    }

    async fn run<C, F>(
        self,
        channel: C,
        mut frames: F,
        mut links: mpsc::UnboundedReceiver<PickUpLink>,
        close: impl Fn(),
    ) where
        C: Channel,
        F: Frames,
    {
        let key = grant_key(self.connection);
        let mut pipe = LinkPipe::new();
        let mut outbox = Outbox::new();
        let mut retry = tokio::time::interval(Duration::from_millis(100));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let ended = loop {
            tokio::select! {
                // A Stop is seen before messages that already wait.
                biased;
                link = links.recv() => {
                    let Some(link) = link else { break Ended::StoppedHere };
                    let Some(grants) = self.grants() else { continue };
                    match pipe.send(&grants, &key, &link, millis_since(self.started)) {
                        Ok(message) => {
                            info!("Sending a link");
                            outbox.queue([message]);
                            self.note(format!(
                                "Link sent to {}. It opens there only if someone presses Open.",
                                self.sender_name
                            ));
                        }
                        Err(why) => self.note(why.to_string()),
                    }
                }
                message = frames.next() => {
                    let Some(message) = message else { break Ended::ClosedByPeer };
                    match self.arrived(&mut pipe, &message) {
                        LinkArrival::Prompt(_) => info!("A link arrived; asking the user"),
                        LinkArrival::Busy => {
                            debug!("A link arrived while another waits; dropped");
                            self.note(format!(
                                "Another link from {} was not shown: one is waiting already.",
                                self.sender_name
                            ));
                        }
                        LinkArrival::Refused(why) => {
                            info!(why, "A link arrived and was refused");
                            self.note(format!("A link from {} was refused: {why}.", self.sender_name));
                        }
                        LinkArrival::Dropped => debug!("A link was dropped"),
                        LinkArrival::CloseChannel { ask_again } => {
                            info!(ask_again, "Too many links that cannot be shown; closing the channel");
                            break Ended::Refused { ask_again };
                        }
                    }
                }
                _ = retry.tick(), if !outbox.is_empty() => {}
            }
            if outbox.flush(&channel) == Flush::Closed {
                break Ended::ClosedByPeer;
            }
        };

        if ended != Ended::ClosedByPeer {
            close();
        }
        if ended == Ended::StoppedHere {
            return;
        }
        // The permission is the open channel: it ends with it, so that no
        // other one can open without a line on screen.
        self.allowed.store(false, Ordering::SeqCst);
        if ended == (Ended::Refused { ask_again: false }) {
            self.denied.store(true, Ordering::SeqCst);
        }
        if let Ok(mut abilities) = self.rules.abilities.lock() {
            abilities.stop(&key, Ability::Link);
        }
        withdraw_link(&self.waiting, &self.view, self.connection);
        if let Some(reply) = &self.tell {
            answer(reply, LINK_CHANNEL_LABEL, AbilityAction::Stop);
        }
        self.note(format!("Pick Up is off for {}.", self.sender_name));
        edit_view(&self.view, |view| {
            // Only this channel's own row: a person may already have allowed
            // the device again, which adds a new, unconnected one.
            view.links
                .retain(|p| p.connection != self.connection || !p.connected);
        });
    }
}
