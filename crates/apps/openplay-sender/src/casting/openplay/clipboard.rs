//! Shared Clipboard, sending side of the cast: asking the receiver to share
//! clipboards, the `clipboard` data channel, and text going both ways.
//!
//! The order is the receiver's: ask for the `clipboard` ability on
//! signaling, and only after its user allowed it open the `clipboard` data
//! channel. Pressing "Share clipboard" here is this side's own yes.
//!
//! On demand only: text leaves this machine when its user presses "Send
//! clipboard" in the window, which reads the clipboard then and hands the
//! text over through [`CastControl`]. Text from the receiver is handed to
//! the window the same way, to be put on the clipboard.
//!
//! Driven from the session loop like `files.rs`: [`ClipboardSharer::step`]
//! every time round, [`ClipboardSharer::next`] in its `select!`, and
//! [`ClipboardSharer::on_ability`] for the receiver's answers.
//!
//! No clipboard text is logged.

use std::time::{Duration, Instant};

use openplay_abilities::clipboard::{
    Arrived, ClipboardItem, ClipboardLink, ClipboardMode, Refused, CLIPBOARD_CHANNEL_LABEL,
};
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{Flush, Outbox};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use openplay_pipeline::{DataChannel, DataChannelEvent, DataChannelEvents};
use openplay_protocol::{AbilityAction, AbilityDenyReason, AbilityMessage, SignalingMessage};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::control::{CastControl, ClipboardShare};

/// The name the receiver's grant is kept under in this cast's own grants.
const RECEIVER: &str = "receiver";

/// How long a new `clipboard` channel may take to open.
pub(super) const OPEN_WAIT: Duration = Duration::from_secs(15);

/// How long the receiver's close is waited for after it said stop.
pub(super) const ENDING_WAIT: Duration = Duration::from_secs(3);

/// How long after telling the receiver "stop" no new request is sent. An
/// answer to the request that was just withdrawn may still be on its way,
/// and requests carry no number to tell answers apart. The wait makes it
/// unlikely that an old Allow is taken as the answer to a new request; it
/// does not rule it out (an Allow delayed by longer is still taken). Even
/// then nothing is shared without a person: the receiver took the old
/// permission away on our "stop", and its accept rule refuses a `clipboard`
/// channel until someone allows the new question. The cost is a channel that
/// does not open.
pub(super) const QUIET_AFTER_STOP: Duration = Duration::from_secs(2);

enum Stage {
    Off,
    /// The receiver's user has been asked.
    Asking,
    Opening {
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
    Sharing {
        link: ClipboardLink,
        outbox: Outbox,
        channel: DataChannel,
        events: DataChannelEvents,
    },
    /// The receiver stopped and is closing the channel; only one end starts
    /// a close (see `files.rs`).
    Ending {
        channel: DataChannel,
        events: DataChannelEvents,
        since: Instant,
    },
}

/// Shared Clipboard for one session, on the sending device.
pub(super) struct ClipboardSharer {
    stage: Stage,
    can_carry: bool,
    /// This side's yes: made when "Share clipboard" is pressed, dropped on
    /// stop. The rules check it like any grant.
    grants: Abilities,
    started: Instant,
    /// When the receiver was last told "stop".
    stop_sent: Option<Instant>,
    /// A "stop" still to be sent: sharing ended on this side, or the
    /// signaling queue had no room for it. Sent on the next round.
    stop_owed: bool,
}

impl ClipboardSharer {
    pub(super) fn new(can_carry: bool) -> Self {
        Self {
            stage: Stage::Off,
            can_carry,
            grants: Abilities::new(PairedStore::new(std::path::PathBuf::new())),
            started: Instant::now(),
            stop_sent: None,
            stop_owed: false,
        }
    }

    fn now(&self) -> Millis {
        Millis(self.started.elapsed().as_millis() as u64)
    }

    /// Waits for the next event on the `clipboard` channel. Never finishes
    /// while there is none to wait for.
    pub(super) async fn next(&mut self) -> Option<DataChannelEvent> {
        match &mut self.stage {
            Stage::Opening { events, .. }
            | Stage::Sharing { events, .. }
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
        if control.take_clipboard_stop() {
            self.stop_here(control, outgoing);
        }
        // A new request waits out the quiet time after a stop.
        let quiet = self.stop_owed
            || self
                .stop_sent
                .is_some_and(|at| at.elapsed() < QUIET_AFTER_STOP);
        if matches!(self.stage, Stage::Off) && !quiet && control.take_clipboard_start() {
            self.ask(control, outgoing);
        }
        match &self.stage {
            Stage::Opening { since, .. } if since.elapsed() >= OPEN_WAIT => {
                warn!("The clipboard channel did not open in time");
                self.end_and_tell(
                    control,
                    "The connection for the clipboard did not open. Try again.",
                );
            }
            Stage::Ending { since, .. } if since.elapsed() >= ENDING_WAIT => {
                self.close();
            }
            _ => {}
        }
        // Text the window read because "Send clipboard" was pressed.
        if let Some(text) = control.take_clipboard_to_send() {
            self.send(control, &text);
        }
        self.flush(control);
    }

    fn ask(&mut self, control: &CastControl, outgoing: &mpsc::Sender<SignalingMessage>) {
        if !self.can_carry {
            control.set_clipboard(ClipboardShare::NotShared(
                "This receiver cannot share clipboards in this cast.".into(),
            ));
            return;
        }
        let request = SignalingMessage::Ability(AbilityMessage::new(
            CLIPBOARD_CHANNEL_LABEL,
            AbilityAction::Request,
        ));
        // Never wait on signaling here; see the ability arm of the session loop.
        if outgoing.try_send(request).is_err() {
            control.set_clipboard(ClipboardShare::NotShared(
                "Could not reach the receiver. Try again.".into(),
            ));
            return;
        }
        info!("Asking the receiver to share clipboards");
        control.set_clipboard(ClipboardShare::Asking);
        self.stage = Stage::Asking;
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
                info!("The receiver allowed sharing clipboards");
                match openplay_pipeline::create_data_channel(webrtcbin, CLIPBOARD_CHANNEL_LABEL) {
                    Ok((channel, events)) => {
                        self.stage = Stage::Opening {
                            channel,
                            events,
                            since: Instant::now(),
                        };
                    }
                    Err(e) => {
                        warn!(%e, "Could not open the clipboard channel");
                        self.end_and_tell(
                            control,
                            "Could not open a connection for the clipboard.",
                        );
                    }
                }
            }
            AbilityAction::Deny { reason } if matches!(self.stage, Stage::Asking) => {
                self.end(control, deny_text(*reason));
            }
            AbilityAction::Stop => {
                info!("The receiver stopped sharing clipboards");
                let text = "The receiver stopped sharing clipboards.";
                match std::mem::replace(&mut self.stage, Stage::Off) {
                    Stage::Off => {}
                    Stage::Asking => self.end(control, text),
                    Stage::Opening {
                        channel, events, ..
                    }
                    | Stage::Sharing {
                        channel, events, ..
                    } => {
                        self.forget_grant();
                        self.stage = Stage::Ending {
                            channel,
                            events,
                            since: Instant::now(),
                        };
                        control.set_clipboard(ClipboardShare::NotShared(text.into()));
                    }
                    ending @ Stage::Ending { .. } => self.stage = ending,
                }
            }
            _ => {}
        }
    }

    /// Whether `action` for `kind` is one this module acts on.
    pub(super) fn handles(kind: &str, action: &AbilityAction) -> bool {
        kind == CLIPBOARD_CHANNEL_LABEL && !matches!(action, AbilityAction::Request)
    }

    /// One event from [`Self::next`].
    pub(super) fn on_event(&mut self, event: Option<DataChannelEvent>, control: &CastControl) {
        match event {
            Some(DataChannelEvent::Open) => self.opened(control),
            Some(DataChannelEvent::Message(frame)) => self.on_frame(&frame, control),
            Some(DataChannelEvent::Error(_)) => {}
            Some(DataChannelEvent::Closed) | None => {
                if matches!(self.stage, Stage::Ending { .. }) {
                    self.stage = Stage::Off;
                } else if !matches!(self.stage, Stage::Off) {
                    self.stage = Stage::Off;
                    self.end_and_tell(control, "The connection for the clipboard closed.");
                }
            }
        }
    }

    fn opened(&mut self, control: &CastControl) {
        match std::mem::replace(&mut self.stage, Stage::Off) {
            Stage::Opening {
                channel, events, ..
            } => {
                // This side's yes, for this session, recorded as a grant so
                // the same rules check it on every text.
                if let Ok(prompt) =
                    self.grants
                        .request(RECEIVER, "receiver", Ability::Clipboard, Scope::Session)
                {
                    let id = prompt.id();
                    self.grants.decide(id, true);
                }
                info!("Clipboards are shared with the receiver");
                control.set_clipboard(ClipboardShare::On);
                self.stage = Stage::Sharing {
                    link: ClipboardLink::new(RECEIVER, ClipboardMode::OnDemand),
                    outbox: Outbox::new(),
                    channel,
                    events,
                };
            }
            other => self.stage = other,
        }
    }

    fn on_frame(&mut self, frame: &[u8], control: &CastControl) {
        let now = self.now();
        let Stage::Sharing { link, .. } = &mut self.stage else {
            return;
        };
        match link.on_frame(&self.grants, frame, now) {
            Arrived::Nothing => {}
            Arrived::Text(text) => {
                info!("Clipboard text arrived");
                control.set_clipboard_arrived(text);
            }
            Arrived::Refused(why) => {
                tracing::debug!(?why, "Clipboard text arrived and was not accepted");
            }
            Arrived::CloseChannel => {
                self.end_and_tell(
                    control,
                    "The receiver answered in a way that is not understood.",
                );
            }
        }
    }

    fn send(&mut self, control: &CastControl, text: &str) {
        let now = self.now();
        let Stage::Sharing { link, outbox, .. } = &mut self.stage else {
            control.set_clipboard_note("Clipboards are not shared with this receiver.".into());
            return;
        };
        match link.send_now(&self.grants, &ClipboardItem::text(text), now) {
            Ok(frames) => {
                info!("Sending clipboard text");
                outbox.queue(frames);
                control.set_clipboard_note("Sending the clipboard to the receiver.".into());
            }
            Err(why) => control.set_clipboard_note(refusal_text(why).into()),
        }
    }

    fn flush(&mut self, control: &CastControl) {
        let Stage::Sharing {
            outbox, channel, ..
        } = &mut self.stage
        else {
            return;
        };
        if outbox.flush(channel) == Flush::Closed {
            self.end_and_tell(control, "The connection for the clipboard closed.");
        }
    }

    /// Stop pressed here: tell the receiver, and close our channel.
    fn stop_here(&mut self, control: &CastControl, outgoing: &mpsc::Sender<SignalingMessage>) {
        if matches!(self.stage, Stage::Off | Stage::Ending { .. }) {
            return;
        }
        self.tell_stop(outgoing);
        self.forget_grant();
        self.close();
        control.set_clipboard(ClipboardShare::Off);
    }

    /// Tells the receiver this side stopped, so it drops the permission and
    /// takes its question or its line off the screen. Never waits on
    /// signaling: a "stop" that does not fit is sent on a later round.
    fn tell_stop(&mut self, outgoing: &mpsc::Sender<SignalingMessage>) {
        let stop = SignalingMessage::Ability(AbilityMessage::new(
            CLIPBOARD_CHANNEL_LABEL,
            AbilityAction::Stop,
        ));
        self.stop_owed = match outgoing.try_send(stop) {
            Ok(()) => false,
            Err(mpsc::error::TrySendError::Full(_)) => true,
            // The session is going away; it takes the permission with it.
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        };
        self.stop_sent = Some(Instant::now());
    }

    /// Ends sharing for a reason that arose on this side (a channel that
    /// would not open, or closed, or carried something not understood), and
    /// has the receiver told on the next round, so it is not left holding a
    /// permission this side no longer uses.
    fn end_and_tell(&mut self, control: &CastControl, text: &str) {
        self.stop_owed = true;
        self.end(control, text);
    }

    fn end(&mut self, control: &CastControl, text: &str) {
        info!(why = text, "Clipboards are not shared");
        self.forget_grant();
        self.close();
        control.set_clipboard(ClipboardShare::NotShared(text.to_string()));
    }

    fn forget_grant(&mut self) {
        self.grants.end_session(RECEIVER);
    }

    fn close(&mut self) {
        match std::mem::replace(&mut self.stage, Stage::Off) {
            Stage::Opening { channel, .. }
            | Stage::Sharing { channel, .. }
            | Stage::Ending { channel, .. } => channel.close(),
            Stage::Off | Stage::Asking => {}
        }
    }

    /// The session is over.
    pub(super) fn session_ended(&mut self, control: &CastControl) {
        self.forget_grant();
        self.close();
        control.clipboard_session_ended();
    }
}

fn deny_text(reason: AbilityDenyReason) -> &'static str {
    match reason {
        AbilityDenyReason::Denied => "Sharing clipboards was not allowed on the receiver.",
        AbilityDenyReason::Busy => "The receiver is busy with another question. Try again.",
        AbilityDenyReason::Unsupported => "This receiver cannot share clipboards.",
        AbilityDenyReason::Other => "The receiver did not allow sharing clipboards.",
    }
}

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
            "Clipboards are not shared with this receiver."
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    //! The sharing glue over a real data channel: two `webrtcbin`s in one
    //! process, this module on the sending end and a `ClipboardLink` on the
    //! other. The test plays the receiver's user: it answers the request.

    use super::*;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use openplay_pipeline::{
        accept_data_channels, create_data_channel, OpenedChannel, ReceiverPipeline, Role, SdpKind,
        SoundSenderPipeline, WebRtcEvent, WebRtcPeer, BASE_CHANNEL_LABEL,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tokio::time::timeout;

    pub(in super::super) const DEADLINE: Duration = Duration::from_secs(60);

    /// Also what the tests of `link.rs` run on.
    pub(in super::super) struct Cast {
        pub(in super::super) sender: SoundSenderPipeline,
        receiver: ReceiverPipeline,
        /// The receiver's accept rule: `clipboard` and `link` only once this
        /// is set.
        pub(in super::super) allowed: Arc<AtomicBool>,
        pub(in super::super) incoming: mpsc::UnboundedReceiver<OpenedChannel>,
        _peers: (WebRtcPeer, WebRtcPeer),
        _base: Vec<OpenedChannel>,
    }

    pub(in super::super) async fn connect() -> Cast {
        gst::init().expect("GStreamer init");
        let receiver = ReceiverPipeline::new().expect("receiver pipeline");
        let allowed = Arc::new(AtomicBool::new(false));
        let rule = Arc::clone(&allowed);
        let (incoming_tx, mut incoming) = mpsc::unbounded_channel::<OpenedChannel>();
        accept_data_channels(
            receiver.webrtcbin(),
            move |label| {
                label == BASE_CHANNEL_LABEL
                    || ([CLIPBOARD_CHANNEL_LABEL, "link"].contains(&label)
                        && rule.load(Ordering::SeqCst))
            },
            incoming_tx,
        );
        let (rx_tx, mut rx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
        let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);

        let tone = gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            .property("volume", 0.0f64)
            .build()
            .expect("audiotestsrc");
        let sender = SoundSenderPipeline::new(tone).expect("sound sender");
        let (tx_tx, mut tx_events) = mpsc::unbounded_channel::<WebRtcEvent>();
        let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
        sender
            .webrtcbin()
            .set_state(gst::State::Ready)
            .expect("webrtcbin to READY");
        let (base, mut base_events) =
            create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).expect("base channel");
        receiver.start().expect("start receiver");
        sender.start().expect("start sender");

        let negotiate = async {
            loop {
                tokio::select! {
                    Some(event) = tx_events.recv() => match event {
                        WebRtcEvent::LocalDescription { sdp, .. } => receiver_peer
                            .set_remote_description(SdpKind::Offer, &sdp)
                            .expect("offer accepted"),
                        WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                            receiver_peer.add_ice_candidate(sdp_mline_index, &candidate);
                        }
                        WebRtcEvent::Failed(reason) => panic!("sender failed: {reason}"),
                        _ => {}
                    },
                    Some(event) = rx_events.recv() => match event {
                        WebRtcEvent::LocalDescription { sdp, .. } => sender_peer
                            .set_remote_description(SdpKind::Answer, &sdp)
                            .expect("answer accepted"),
                        WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                            sender_peer.add_ice_candidate(sdp_mline_index, &candidate);
                        }
                        WebRtcEvent::Failed(reason) => panic!("receiver failed: {reason}"),
                        _ => {}
                    },
                    Some(event) = base_events.recv() => {
                        assert_eq!(event, DataChannelEvent::Open);
                        break;
                    }
                }
            }
        };
        timeout(DEADLINE, negotiate).await.expect("never connected");
        let receiver_base = timeout(DEADLINE, incoming.recv())
            .await
            .expect("no base channel at the receiver")
            .expect("incoming ended");
        Cast {
            sender,
            receiver,
            allowed,
            incoming,
            _peers: (sender_peer, receiver_peer),
            _base: vec![(base, base_events), receiver_base],
        }
    }

    /// Grants where the device named `RECEIVER` may share clipboards: what
    /// the receiver's own link checks on its side.
    fn peer_grants() -> Abilities {
        let mut grants = Abilities::new(PairedStore::new(std::path::PathBuf::new()));
        let id = grants
            .request(RECEIVER, "peer", Ability::Clipboard, Scope::Session)
            .unwrap()
            .id();
        grants.decide(id, true);
        grants
    }

    /// Drives the sending side as the session loop does, until `done`.
    async fn drive(
        sharer: &mut ClipboardSharer,
        control: &CastControl,
        outgoing: &mpsc::Sender<SignalingMessage>,
        mut done: impl FnMut(&mut ClipboardSharer) -> bool,
    ) {
        let run = async {
            loop {
                sharer.step(control, outgoing);
                if done(sharer) {
                    return;
                }
                tokio::select! {
                    event = sharer.next() => sharer.on_event(event, control),
                    _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                }
            }
        };
        timeout(DEADLINE, run)
            .await
            .unwrap_or_else(|_| panic!("timed out at {:?}", control.clipboard()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn clipboards_are_shared_after_the_receiver_allows_and_text_crosses_both_ways() {
        let mut cast = connect().await;
        let control = CastControl::new(None);
        control.set_files_possible(true);
        let (outgoing, mut signaling) = mpsc::channel::<SignalingMessage>(8);
        let mut sharer = ClipboardSharer::new(true);

        // 1. "Share clipboard": the receiver is asked. No channel yet.
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert_eq!(control.clipboard(), ClipboardShare::Asking);
        assert_eq!(
            signaling.try_recv().ok(),
            Some(SignalingMessage::Ability(AbilityMessage::new(
                "clipboard",
                AbilityAction::Request
            )))
        );
        assert!(
            cast.incoming.try_recv().is_err(),
            "no channel before the grant"
        );
        assert!(ClipboardSharer::handles("clipboard", &AbilityAction::Grant));
        assert!(!ClipboardSharer::handles("files", &AbilityAction::Grant));

        // Text handed over before clipboards are shared goes nowhere.
        control.send_clipboard("too early".to_string());
        assert_eq!(control.take_clipboard_to_send(), None);

        // 2. The receiver's user allows it.
        cast.allowed.store(true, Ordering::SeqCst);
        sharer.on_ability(&AbilityAction::Grant, &control, cast.sender.webrtcbin());
        drive(&mut sharer, &control, &outgoing, |_| {
            control.clipboard() == ClipboardShare::On
        })
        .await;
        let (their_channel, mut their_events) = timeout(DEADLINE, cast.incoming.recv())
            .await
            .expect("the receiver never saw the `clipboard` channel")
            .expect("incoming ended");
        assert_eq!(their_channel.label(), "clipboard");
        let mut their_link = ClipboardLink::new(RECEIVER, ClipboardMode::OnDemand);
        let their_grants = peer_grants();

        // 3. "Send clipboard" here: the text reaches the receiver.
        let text = "copied on the laptop ✓";
        control.send_clipboard(text.to_string());
        let mut got = None;
        drive(&mut sharer, &control, &outgoing, |_| {
            while let Some(event) = their_events.try_recv() {
                if let DataChannelEvent::Message(frame) = event {
                    if let Arrived::Text(t) = their_link.on_frame(&their_grants, &frame, Millis(0))
                    {
                        got = Some(t);
                    }
                }
            }
            got.is_some()
        })
        .await;
        assert_eq!(got.as_deref(), Some(text));
        assert_eq!(
            control.clipboard_note().as_deref(),
            Some("Sending the clipboard to the receiver.")
        );

        // 4. Text from the receiver is handed to the window here.
        let reply = "x".repeat(40_000);
        for frame in their_link
            .send_now(&their_grants, &ClipboardItem::text(&reply), Millis(1))
            .unwrap()
        {
            their_channel.send(&frame).expect("receiver sends a frame");
        }
        let mut arrived = None;
        drive(&mut sharer, &control, &outgoing, |_| {
            arrived = arrived.take().or_else(|| control.take_clipboard_arrived());
            arrived.is_some()
        })
        .await;
        assert_eq!(arrived.as_deref(), Some(reply.as_str()));

        // 5. The receiver stops: this side says so and leaves the close to it.
        sharer.on_ability(&AbilityAction::Stop, &control, cast.sender.webrtcbin());
        assert!(matches!(control.clipboard(), ClipboardShare::NotShared(_)));
        assert!(matches!(sharer.stage, Stage::Ending { .. }));
        assert!(
            their_channel.is_open(),
            "the sender must not have closed it"
        );
        control.send_clipboard("after the stop".to_string());
        assert_eq!(control.take_clipboard_to_send(), None);
        their_channel.close();
        drive(&mut sharer, &control, &outgoing, |sharer| {
            matches!(sharer.stage, Stage::Off)
        })
        .await;

        // 6. Shared again, and this time the channel just closes under us
        //    (the receiver ended it). This side says so, and tells the
        //    receiver to stop, so it is not left holding the permission.
        while signaling.try_recv().is_ok() {}
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert_eq!(control.clipboard(), ClipboardShare::Asking);
        assert!(signaling.try_recv().is_ok(), "asked again");
        sharer.on_ability(&AbilityAction::Grant, &control, cast.sender.webrtcbin());
        drive(&mut sharer, &control, &outgoing, |_| {
            control.clipboard() == ClipboardShare::On
        })
        .await;
        let (again, _again_events) = timeout(DEADLINE, cast.incoming.recv())
            .await
            .expect("the receiver never saw the new `clipboard` channel")
            .expect("incoming ended");
        again.close();
        drive(&mut sharer, &control, &outgoing, |_| {
            matches!(control.clipboard(), ClipboardShare::NotShared(_))
        })
        .await;
        sharer.step(&control, &outgoing);
        assert_eq!(
            signaling.try_recv().ok(),
            Some(SignalingMessage::Ability(AbilityMessage::new(
                "clipboard",
                AbilityAction::Stop
            )))
        );

        sharer.session_ended(&control);
        cast.sender.stop().ok();
        cast.receiver.stop().ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_deny_a_cancel_or_a_cast_without_data_channels_shares_nothing() {
        gst::init().expect("GStreamer init");
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .build()
            .expect("webrtcbin");
        let (outgoing, mut signaling) = mpsc::channel::<SignalingMessage>(8);

        // No data channels in this cast.
        let control = CastControl::new(None);
        control.set_files_possible(true);
        let mut sharer = ClipboardSharer::new(false);
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert!(matches!(control.clipboard(), ClipboardShare::NotShared(_)));
        assert!(signaling.try_recv().is_err());

        // Denied on the receiver.
        let control = CastControl::new(None);
        control.set_files_possible(true);
        let mut sharer = ClipboardSharer::new(true);
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert!(signaling.try_recv().is_ok());
        sharer.on_ability(
            &AbilityAction::Deny {
                reason: AbilityDenyReason::Denied,
            },
            &control,
            &webrtcbin,
        );
        assert_eq!(
            control.clipboard(),
            ClipboardShare::NotShared("Sharing clipboards was not allowed on the receiver.".into())
        );

        // Cancel while the receiver is being asked: it is told, and a late
        // Allow opens nothing.
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert!(signaling.try_recv().is_ok());
        control.stop_clipboard();
        sharer.step(&control, &outgoing);
        assert_eq!(control.clipboard(), ClipboardShare::Off);
        assert_eq!(
            signaling.try_recv().ok(),
            Some(SignalingMessage::Ability(AbilityMessage::new(
                "clipboard",
                AbilityAction::Stop
            )))
        );
        sharer.on_ability(&AbilityAction::Grant, &control, &webrtcbin);
        assert!(matches!(sharer.stage, Stage::Off));
        assert_eq!(control.clipboard(), ClipboardShare::Off);

        // "Share clipboard" pressed again at once. An Allow for the request
        // that was just withdrawn may still be on its way, and nothing in a
        // grant says which request it answers. So no new request goes out
        // for a short time, and a grant that comes in that time is not taken.
        control.start_clipboard();
        sharer.step(&control, &outgoing);
        assert!(
            signaling.try_recv().is_err(),
            "no new request in the quiet time"
        );
        sharer.on_ability(&AbilityAction::Grant, &control, &webrtcbin);
        assert!(
            matches!(sharer.stage, Stage::Off),
            "the old grant opened nothing"
        );
        tokio::time::sleep(QUIET_AFTER_STOP + Duration::from_millis(100)).await;
        sharer.step(&control, &outgoing);
        assert_eq!(
            signaling.try_recv().ok(),
            Some(SignalingMessage::Ability(AbilityMessage::new(
                "clipboard",
                AbilityAction::Request
            )))
        );
        assert_eq!(control.clipboard(), ClipboardShare::Asking);

        // A grant that was never asked for is ignored too.
        let control = CastControl::new(None);
        let mut sharer = ClipboardSharer::new(true);
        sharer.on_ability(&AbilityAction::Grant, &control, &webrtcbin);
        assert!(matches!(sharer.stage, Stage::Off));
    }
}
