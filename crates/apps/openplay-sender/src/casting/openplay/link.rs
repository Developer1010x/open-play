//! Pick Up (#197), sending side of the cast: asking the receiver, the `link`
//! data channel, links the person here sends, and links from the receiver
//! that wait here for Open.
//!
//! The order is that of `clipboard.rs`: ask for the `link` ability on
//! signaling, and only after the receiver's user allowed it open the `link`
//! data channel. Pressing "Pick Up" here is this side's own yes.
//!
//! A link from the receiver is checked, shown with its host, and opened only
//! after Open was pressed on it (`openplay_abilities`, `link`). One waits at
//! a time.
//!
//! No link, host or part of one is logged.

use std::time::Instant;

use openplay_abilities::input::Millis;
use openplay_abilities::platform::{open_link_with, opened_text, OpenLink, SystemUrlOpener};
use openplay_abilities::quick_send::{Flush, Outbox};
use openplay_abilities::{
    Abilities, Ability, LinkAnswer, LinkArrival, LinkPipe, LinkPrompt, Scope, LINK_CHANNEL_LABEL,
    MAX_DISMISSED_LINKS_IN_A_ROW,
};
use openplay_crypto::pairing::PairedStore;
use openplay_pipeline::{DataChannel, DataChannelEvent, DataChannelEvents};
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage, SignalingMessage};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::clipboard::{ENDING_WAIT, OPEN_WAIT, QUIET_AFTER_STOP};
use crate::control::CastControl;
use crate::pick_up::LinkShare;

/// The name the receiver's grant is kept under in this cast's own grants.
const RECEIVER: &str = "receiver";

enum Stage {
    Off,
    /// The receiver's user has been asked.
    Asking,
    Opening {
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
    On {
        pipe: LinkPipe,
        outbox: Outbox,
        channel: DataChannel,
        events: DataChannelEvents,
        /// Links dismissed here since the last one that was opened.
        dismissed: u32,
    },
    /// The receiver stopped and is closing the channel; only one end starts
    /// a close (see `files.rs`).
    Ending {
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
}

/// Pick Up for one session, on the sending device.
pub(super) struct LinkSharer {
    stage: Stage,
    can_carry: bool,
    /// This side's yes, checked by the rules like any grant.
    grants: Abilities,
    /// The receiver's link that waits for a person here.
    waiting: LinkPrompt,
    /// How a link is opened. Replaced in tests.
    open: OpenLink,
    started: Instant,
    /// When the receiver was last told "stop".
    stop_sent: Option<Instant>,
    /// A "stop" still to be sent. Sent on the next round.
    stop_owed: bool,
}

impl LinkSharer {
    pub(super) fn new(can_carry: bool) -> Self {
        Self {
            stage: Stage::Off,
            can_carry,
            grants: Abilities::new(PairedStore::new(std::path::PathBuf::new())),
            waiting: LinkPrompt::new(),
            open: open_link_with(std::sync::Arc::new(SystemUrlOpener)),
            started: Instant::now(),
            stop_sent: None,
            stop_owed: false,
        }
    }

    fn now(&self) -> Millis {
        Millis(self.started.elapsed().as_millis() as u64)
    }

    /// Waits for the next event on the `link` channel. Never finishes while
    /// there is none to wait for.
    pub(super) async fn next(&mut self) -> Option<DataChannelEvent> {
        match &mut self.stage {
            Stage::Opening { events, .. }
            | Stage::On { events, .. }
            | Stage::Ending { events, .. } => events.recv().await,
            Stage::Off | Stage::Asking => std::future::pending().await,
        }
    }

    /// Takes what the window asked for, and sends what can be sent now.
    pub(super) fn step(
        &mut self,
        control: &CastControl,
        outgoing: &mpsc::Sender<SignalingMessage>,
    ) {
        if self.stop_owed {
            self.tell_stop(outgoing);
        }
        if control.pick_up().take_stop() {
            self.stop_here(control, outgoing);
        }
        // A new request waits out the quiet time after a stop, for the reason
        // given at `QUIET_AFTER_STOP`.
        let quiet = self.stop_owed
            || self
                .stop_sent
                .is_some_and(|at| at.elapsed() < QUIET_AFTER_STOP);
        if matches!(self.stage, Stage::Off) && !quiet && control.pick_up().take_start() {
            self.ask(control, outgoing);
        }
        match &self.stage {
            Stage::Opening { since, .. } if since.elapsed() >= OPEN_WAIT => {
                warn!("The link channel did not open in time");
                self.end_and_tell(control, "The connection for links did not open. Try again.");
            }
            Stage::Ending { since, .. } if since.elapsed() >= ENDING_WAIT => self.close(),
            _ => {}
        }
        let answer = control.pick_up().take_answer();
        if let Some((id, open)) = answer {
            let answered = self.waiting.answer(&self.grants, id, open);
            let mut too_many = false;
            if let (Stage::On { dismissed, .. }, true) =
                (&mut self.stage, answered != LinkAnswer::Stale)
            {
                *dismissed = if open { 0 } else { *dismissed + 1 };
                too_many = *dismissed >= MAX_DISMISSED_LINKS_IN_A_ROW;
            }
            if too_many {
                self.end_and_tell(control, "Pick Up is off: too many links were dismissed.");
            }
            if let LinkAnswer::Open(link) = answered {
                info!("Opening a link after Open was pressed");
                // The system may ask the person something first, so the cast
                // does not wait for it.
                let (opening, control) = ((self.open)(link), control.clone());
                tokio::spawn(async move {
                    let text = opened_text(&opening.await);
                    control.pick_up().set_note(text);
                });
            }
        }
        self.send(control);
    }

    fn ask(&mut self, control: &CastControl, outgoing: &mpsc::Sender<SignalingMessage>) {
        let not_on = |text: &str| {
            control
                .pick_up()
                .set_status(LinkShare::NotOn(text.to_string()));
        };
        if !self.can_carry {
            not_on("This receiver cannot use Pick Up in this cast.");
            return;
        }
        // Never wait on signaling here; see the ability arm of the session loop.
        if outgoing.try_send(message(AbilityAction::Request)).is_err() {
            not_on("Could not reach the receiver. Try again.");
            return;
        }
        info!("Asking the receiver for Pick Up");
        control.pick_up().set_status(LinkShare::Asking);
        self.stage = Stage::Asking;
    }

    /// Whether `action` for `kind` is one this module acts on.
    pub(super) fn handles(kind: &str, action: &AbilityAction) -> bool {
        kind == LINK_CHANNEL_LABEL && !matches!(action, AbilityAction::Request)
    }

    /// The receiver's answer to our request, or its Stop.
    pub(super) fn on_ability(
        &mut self,
        action: &AbilityAction,
        control: &CastControl,
        webrtcbin: &gstreamer::Element,
    ) {
        match action {
            // Counted only if we asked.
            AbilityAction::Grant if matches!(self.stage, Stage::Asking) => {
                info!("The receiver allowed Pick Up");
                match openplay_pipeline::create_data_channel(webrtcbin, LINK_CHANNEL_LABEL) {
                    Ok((channel, events)) => {
                        self.stage = Stage::Opening {
                            channel,
                            events,
                            since: Instant::now(),
                        };
                    }
                    Err(e) => {
                        warn!(%e, "Could not open the link channel");
                        self.end_and_tell(control, "Could not open a connection for links.");
                    }
                }
            }
            AbilityAction::Deny { reason } if matches!(self.stage, Stage::Asking) => {
                self.end(control, deny_text(*reason));
            }
            AbilityAction::Stop => {
                let text = "The receiver turned Pick Up off.";
                match std::mem::replace(&mut self.stage, Stage::Off) {
                    Stage::Off => {}
                    Stage::Asking => self.end(control, text),
                    Stage::Opening {
                        channel, events, ..
                    }
                    | Stage::On {
                        channel, events, ..
                    } => {
                        info!("The receiver turned Pick Up off");
                        self.forget();
                        self.stage = Stage::Ending {
                            channel,
                            events,
                            since: Instant::now(),
                        };
                        control
                            .pick_up()
                            .set_status(LinkShare::NotOn(text.to_string()));
                    }
                    ending @ Stage::Ending { .. } => self.stage = ending,
                }
            }
            _ => {}
        }
    }

    /// One event from [`Self::next`].
    pub(super) fn on_event(&mut self, event: Option<DataChannelEvent>, control: &CastControl) {
        match event {
            Some(DataChannelEvent::Open) => self.opened(control),
            Some(DataChannelEvent::Message(message)) => self.on_message(&message, control),
            Some(DataChannelEvent::Error(_)) => {}
            Some(DataChannelEvent::Closed) | None => {
                match std::mem::replace(&mut self.stage, Stage::Off) {
                    Stage::Off | Stage::Ending { .. } => {}
                    _ => self.end_and_tell(control, "The connection for links closed."),
                }
            }
        }
    }

    fn opened(&mut self, control: &CastControl) {
        match std::mem::replace(&mut self.stage, Stage::Off) {
            Stage::Opening {
                channel, events, ..
            } => {
                let asked =
                    self.grants
                        .request(RECEIVER, "receiver", Ability::Link, Scope::Session);
                if let Ok(id) = asked.map(|prompt| prompt.id()) {
                    self.grants.decide(id, true);
                }
                info!("Pick Up is on with the receiver");
                control.pick_up().set_status(LinkShare::On);
                self.stage = Stage::On {
                    pipe: LinkPipe::new(),
                    outbox: Outbox::new(),
                    channel,
                    events,
                    dismissed: 0,
                };
            }
            other => self.stage = other,
        }
    }

    fn on_message(&mut self, message: &[u8], control: &CastControl) {
        let now = self.now();
        let Stage::On { pipe, .. } = &mut self.stage else {
            return;
        };
        let note = |text: String| control.pick_up().set_note(text);
        match pipe.on_message(
            &mut self.waiting,
            &self.grants,
            RECEIVER,
            RECEIVER,
            message,
            now,
        ) {
            LinkArrival::Prompt(offer) => {
                info!("A link arrived; asking the user");
                control.pick_up().set_offer(offer);
            }
            LinkArrival::Busy => {
                debug!("A link arrived while another waits; dropped");
                note("Another link was not shown: one is waiting already.".to_string());
            }
            LinkArrival::Refused(why) => {
                info!(why, "A link arrived and was refused");
                note(format!("A link from the receiver was refused: {why}."));
            }
            LinkArrival::Dropped => debug!("A link was dropped"),
            LinkArrival::CloseChannel { .. } => self.end_and_tell(
                control,
                "The receiver sent too many links that cannot be shown.",
            ),
        }
    }

    /// Sends the link the window handed over, and what still waits.
    fn send(&mut self, control: &CastControl) {
        let link = control.pick_up().take_to_send();
        let now = self.now();
        let Stage::On {
            pipe,
            outbox,
            channel,
            ..
        } = &mut self.stage
        else {
            return;
        };
        if let Some(link) = link {
            let note = match pipe.send(&self.grants, RECEIVER, &link, now) {
                Ok(message) => {
                    info!("Sending a link");
                    outbox.queue([message]);
                    "Link sent. It opens on the receiver only if someone presses Open there."
                        .to_string()
                }
                Err(why) => why.to_string(),
            };
            control.pick_up().set_note(note);
        }
        if outbox.flush(channel) == Flush::Closed {
            self.end_and_tell(control, "The connection for links closed.");
        }
    }

    /// Stop pressed here: tell the receiver, and close our channel.
    fn stop_here(&mut self, control: &CastControl, outgoing: &mpsc::Sender<SignalingMessage>) {
        if matches!(self.stage, Stage::Off | Stage::Ending { .. }) {
            return;
        }
        self.tell_stop(outgoing);
        self.forget();
        self.close();
        control.pick_up().set_status(LinkShare::Off);
    }

    /// Tells the receiver this side stopped, so it drops the permission and
    /// takes its question off the screen. Never waits on signaling: a "stop"
    /// that does not fit is sent on a later round.
    fn tell_stop(&mut self, outgoing: &mpsc::Sender<SignalingMessage>) {
        self.stop_owed = matches!(
            outgoing.try_send(message(AbilityAction::Stop)),
            Err(mpsc::error::TrySendError::Full(_))
        );
        self.stop_sent = Some(Instant::now());
    }

    /// Ends it for a reason that arose on this side, and has the receiver
    /// told on the next round.
    fn end_and_tell(&mut self, control: &CastControl, text: &str) {
        self.stop_owed = true;
        self.end(control, text);
    }

    fn end(&mut self, control: &CastControl, text: &str) {
        info!(why = text, "Pick Up is off");
        self.forget();
        self.close();
        control
            .pick_up()
            .set_status(LinkShare::NotOn(text.to_string()));
    }

    /// This side's yes goes, and with it a link that waits.
    fn forget(&mut self) {
        self.grants.end_session(RECEIVER);
        self.waiting.end_session(RECEIVER);
    }

    fn close(&mut self) {
        match std::mem::replace(&mut self.stage, Stage::Off) {
            Stage::Opening { channel, .. }
            | Stage::On { channel, .. }
            | Stage::Ending { channel, .. } => channel.close(),
            Stage::Off | Stage::Asking => {}
        }
    }

    /// The session is over. The channel is not closed here: the pipeline stops
    /// next and takes it along, and a close that runs while the connection is
    /// taken apart can crash GStreamer (`usrsctp`) or keep it from stopping.
    pub(super) fn session_ended(&mut self, control: &CastControl) {
        self.forget();
        self.stage = Stage::Off;
        control.pick_up().session_ended();
    }
}

fn message(action: AbilityAction) -> SignalingMessage {
    SignalingMessage::Ability(AbilityMessage::new(LINK_CHANNEL_LABEL, action))
}

fn deny_text(reason: AbilityDenyReason) -> &'static str {
    match reason {
        AbilityDenyReason::Denied => "Pick Up was not allowed on the receiver.",
        AbilityDenyReason::Busy => "The receiver is busy with another question. Try again.",
        AbilityDenyReason::Unsupported => "This receiver cannot use Pick Up.",
        AbilityDenyReason::Other => "The receiver did not allow Pick Up.",
    }
}

#[cfg(test)]
mod tests {
    //! Over a real data channel: two `webrtcbin`s in one process, this module
    //! on the sending end, the shared rules of `openplay-abilities` on the
    //! other, and a fake in place of the browser.

    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::time::Duration;

    use openplay_abilities::platform::fake::FakeUrlOpener;
    use openplay_abilities::validate_link;
    use openplay_pipeline::OpenedChannel;
    use tokio::time::timeout;

    use super::super::clipboard::tests::{connect, Cast, DEADLINE};
    use super::*;

    struct Rig {
        cast: Cast,
        control: CastControl,
        sharer: LinkSharer,
        outgoing: mpsc::Sender<SignalingMessage>,
        signaling: mpsc::Receiver<SignalingMessage>,
        opener: Arc<FakeUrlOpener>,
    }

    impl Rig {
        async fn new() -> Self {
            let control = CastControl::new(None);
            control.set_files_possible(true);
            let (outgoing, signaling) = mpsc::channel(8);
            let opener = Arc::new(FakeUrlOpener::default());
            let mut sharer = LinkSharer::new(true);
            sharer.open = open_link_with(Arc::clone(&opener));
            Self {
                cast: connect().await,
                control,
                sharer,
                outgoing,
                signaling,
                opener,
            }
        }

        /// Runs the sending side as the session loop does, until `done`.
        async fn drive(&mut self, mut done: impl FnMut(&CastControl) -> bool) {
            let run = async {
                loop {
                    self.sharer.step(&self.control, &self.outgoing);
                    if done(&self.control) {
                        return;
                    }
                    tokio::select! {
                        event = self.sharer.next() => self.sharer.on_event(event, &self.control),
                        _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                    }
                }
            };
            timeout(DEADLINE, run)
                .await
                .unwrap_or_else(|_| panic!("timed out at {:?}", self.control.pick_up().status()));
        }

        fn status(&self) -> LinkShare {
            self.control.pick_up().status().clone()
        }

        fn next_signal(&mut self) -> Option<SignalingMessage> {
            self.signaling.try_recv().ok()
        }

        /// "Pick Up" here, Allow at the receiver, and the channel is open.
        async fn turn_on(&mut self) -> OpenedChannel {
            self.control.pick_up().start();
            self.sharer.step(&self.control, &self.outgoing);
            assert_eq!(self.status(), LinkShare::Asking);
            assert_eq!(self.next_signal(), Some(message(AbilityAction::Request)));
            assert!(
                self.cast.incoming.try_recv().is_err(),
                "no channel before the grant"
            );
            self.cast.allowed.store(true, Ordering::SeqCst);
            self.sharer.on_ability(
                &AbilityAction::Grant,
                &self.control,
                self.cast.sender.webrtcbin(),
            );
            self.drive(|c| *c.pick_up().status() == LinkShare::On).await;
            let opened = timeout(DEADLINE, self.cast.incoming.recv())
                .await
                .expect("the receiver never saw the `link` channel")
                .expect("incoming ended");
            assert_eq!(opened.0.label(), "link");
            opened
        }

        async fn offered(&mut self) -> openplay_abilities::LinkOffer {
            self.drive(|c| c.pick_up().offer().is_some()).await;
            let offer = self.control.pick_up().offer().cloned();
            offer.unwrap()
        }

        async fn noted(&mut self, words: &str) {
            self.drive(|c| c.pick_up().note().is_some_and(|n| n.contains(words)))
                .await;
        }
    }

    /// Sends from the receiver's end. A channel that is still busy with the
    /// message before is tried again, as `Outbox` does in the app.
    async fn say(channel: &DataChannel, message: &[u8]) {
        let mut outbox = Outbox::new();
        outbox.queue([message.to_vec()]);
        let sent = async {
            while !outbox.is_empty() {
                assert_ne!(outbox.flush(channel), Flush::Closed);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        timeout(DEADLINE, sent).await.expect("the message leaves");
    }

    fn peer_grants() -> Abilities {
        let mut grants = Abilities::new(PairedStore::new(std::path::PathBuf::new()));
        let id = grants
            .request("peer", "Laptop", Ability::Link, Scope::Session)
            .unwrap()
            .id();
        grants.decide(id, true);
        grants
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_link_crosses_the_channel_both_ways_and_opens_only_after_open() {
        let mut rig = Rig::new().await;
        let (channel, mut events) = rig.turn_on().await;

        // 1. From here to the receiver: one message, the link's own text.
        let link = validate_link("https://example.org/a?b=1").unwrap();
        rig.control.pick_up().send(link);
        let mut got = None;
        rig.drive(|_| {
            while let Some(event) = events.try_recv() {
                if let DataChannelEvent::Message(m) = event {
                    got = Some(m);
                }
            }
            got.is_some()
        })
        .await;
        let got = got.unwrap();
        assert_eq!(&got[..], b"https://example.org/a?b=1");
        let mut their_prompt = LinkPrompt::new();
        let arrival = LinkPipe::new().on_message(
            &mut their_prompt,
            &peer_grants(),
            "peer",
            "Laptop",
            &got,
            Millis(0),
        );
        assert!(matches!(arrival, LinkArrival::Prompt(_)), "{arrival:?}");

        // 2. From the receiver to here: shown with its host, opened by Open
        //    and by nothing else.
        say(&channel, b"https://two.example/page").await;
        let offer = rig.offered().await;
        assert_eq!(offer.host, "two.example");
        assert_eq!(offer.url, "https://two.example/page");

        // A second one while it waits is dropped.
        say(&channel, b"https://three.example/").await;
        rig.noted("one is waiting already").await;
        assert_eq!(rig.control.pick_up().offer(), Some(&offer));
        assert!(rig.opener.opened().is_empty());

        rig.control.pick_up().answer(offer.id, true);
        rig.noted("handed to the browser").await;
        let opened: Vec<String> = rig.opener.opened().iter().map(|u| u.to_string()).collect();
        assert_eq!(opened, ["https://two.example/page"]);
        assert!(rig.control.pick_up().offer().is_none());

        // 3. Dismiss opens nothing.
        say(&channel, b"https://four.example/").await;
        let offer = rig.offered().await;
        rig.control.pick_up().answer(offer.id, false);
        rig.sharer.step(&rig.control, &rig.outgoing);
        assert!(!rig.sharer.waiting.is_pending());

        // 4. Stop at the receiver takes a waiting link down, and this side
        //    leaves the close to it.
        say(&channel, b"https://five.example/").await;
        rig.offered().await;
        rig.sharer.on_ability(
            &AbilityAction::Stop,
            &rig.control,
            rig.cast.sender.webrtcbin(),
        );
        assert!(rig.control.pick_up().offer().is_none());
        assert!(!rig.sharer.waiting.is_pending());
        assert!(matches!(rig.status(), LinkShare::NotOn(_)));
        assert!(channel.is_open(), "the sender must not have closed it");
        assert_eq!(rig.opener.opened().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn hostile_links_from_the_receiver_are_never_shown_and_end_pick_up() {
        let mut rig = Rig::new().await;
        let (channel, _events) = rig.turn_on().await;
        for bad in [
            "javascript:alert(1)",
            "https://good.com@evil.com/",
            "https://example.org/\u{202E}gpj",
        ] {
            say(&channel, bad.as_bytes()).await;
        }
        rig.drive(|c| {
            assert!(c.pick_up().offer().is_none());
            matches!(c.pick_up().status(), LinkShare::NotOn(_))
        })
        .await;
        // The receiver is told, so that it takes its permission back.
        rig.sharer.step(&rig.control, &rig.outgoing);
        assert_eq!(rig.next_signal(), Some(message(AbilityAction::Stop)));
        assert!(rig.opener.opened().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn three_links_dismissed_in_a_row_end_pick_up() {
        let mut rig = Rig::new().await;
        let (channel, _events) = rig.turn_on().await;
        for (n, open) in [false, true, false, false, false].into_iter().enumerate() {
            say(&channel, format!("https://example.org/{n}").as_bytes()).await;
            let id = rig.offered().await.id;
            assert_eq!(rig.status(), LinkShare::On, "after {n}");
            rig.control.pick_up().answer(id, open);
            rig.sharer.step(&rig.control, &rig.outgoing);
        }
        assert!(matches!(rig.status(), LinkShare::NotOn(_)));
        rig.sharer.step(&rig.control, &rig.outgoing);
        assert_eq!(rig.next_signal(), Some(message(AbilityAction::Stop)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stop_here_or_the_end_of_the_session_withdraws_a_waiting_link() {
        for end_session in [false, true] {
            let mut rig = Rig::new().await;
            let (channel, mut events) = rig.turn_on().await;
            say(&channel, b"https://example.org/").await;
            let offer = rig.offered().await;
            if end_session {
                rig.sharer.session_ended(&rig.control);
                assert!(matches!(rig.sharer.stage, Stage::Off));
            } else {
                rig.control.pick_up().stop();
                // Off the screen at once, before the cast's next round.
                assert!(rig.control.pick_up().offer().is_none());
                rig.sharer.step(&rig.control, &rig.outgoing);
                assert_eq!(rig.next_signal(), Some(message(AbilityAction::Stop)));
            }
            assert_eq!(rig.status(), LinkShare::Off);
            assert!(!rig.sharer.waiting.is_pending());
            // A late press opens nothing.
            rig.control.pick_up().answer(offer.id, true);
            rig.sharer.step(&rig.control, &rig.outgoing);
            assert!(rig.opener.opened().is_empty());
            if !end_session {
                let closed = async {
                    while events
                        .recv()
                        .await
                        .is_some_and(|e| e != DataChannelEvent::Closed)
                    {}
                };
                timeout(DEADLINE, closed).await.expect("it closes");
            }
        }
    }

    #[tokio::test]
    async fn a_deny_or_a_session_that_may_not_use_it_sends_nothing() {
        gstreamer::init().unwrap();
        let webrtcbin = gstreamer::ElementFactory::make("webrtcbin")
            .build()
            .unwrap();
        let (outgoing, mut signaling) = mpsc::channel(8);
        let control = CastControl::new(None);

        // Files-only sessions and casts without data channels.
        let mut sharer = LinkSharer::new(false);
        control.pick_up().start();
        sharer.step(&control, &outgoing);
        assert!(matches!(control.pick_up().status(), LinkShare::NotOn(_)));
        assert!(signaling.try_recv().is_err());

        let mut sharer = LinkSharer::new(true);
        // A grant nobody asked for.
        sharer.on_ability(&AbilityAction::Grant, &control, &webrtcbin);
        assert!(matches!(sharer.stage, Stage::Off));
        for reason in [
            AbilityDenyReason::Denied,
            AbilityDenyReason::Busy,
            AbilityDenyReason::Unsupported,
        ] {
            control.pick_up().start();
            sharer.step(&control, &outgoing);
            assert_eq!(
                signaling.try_recv().ok(),
                Some(message(AbilityAction::Request))
            );
            sharer.on_ability(&AbilityAction::Deny { reason }, &control, &webrtcbin);
            assert_eq!(
                *control.pick_up().status(),
                LinkShare::NotOn(deny_text(reason).to_string())
            );
        }
        // A link handed over while it is off goes nowhere.
        control
            .pick_up()
            .send(validate_link("https://example.org/").unwrap());
        assert!(control.pick_up().take_to_send().is_none());
    }
}
