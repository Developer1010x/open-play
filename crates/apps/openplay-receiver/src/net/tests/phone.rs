//! Touch control, Camera Link, Notice Sync and Pick Up over real data channels
//! into the receiver's own session loop.
//!
//! A fake phone: a sound-only `webrtcbin` sender and the wire codecs of
//! `openplay-abilities`. It is let in through Allow and the code (`join`),
//! offers to the real `SessionLoop`, which builds the real
//! `ReceiverPipeline` with its real accept rule, and then asks for an
//! ability, opens its channel and writes to it. The injector, the desktop,
//! the browser and the virtual camera are fakes; nothing else is.
//!
//! For each ability: granted, it works; not granted, the channel is closed;
//! revoked, the channel is closed (and for touch control every input held
//! is released).
//!
//! One process on one machine. Needs the `nice` plugin and `sctpenc` /
//! `sctpdec` from `gst-plugins-bad`.

use std::time::Duration;

use gstreamer as gst;
use openplay_abilities::camera_link::{
    encode_frame, encode_start, read_from_computer, DeviceError, DevicePath, Frame, FromComputer,
    StreamParams, VirtualCamera, CAMERA_CHANNEL_LABEL,
};
use openplay_abilities::input::{encode_heartbeat, INPUT_CHANNEL_LABEL};
use openplay_abilities::notice_sync::{encode_post, sanitize, RawNotice, NOTICES_CHANNEL_LABEL};
use openplay_abilities::platform::fake::{FakeInputInjector, FakeUrlOpener};
use openplay_abilities::platform::{open_link_with, InputEvent};
use openplay_abilities::quick_send::{Flush, Outbox};
use openplay_abilities::{validate_link, Ability, LINK_CHANNEL_LABEL};
use openplay_pipeline::{
    create_data_channel, DataChannel, DataChannelEvent, DataChannelEvents, SoundSenderPipeline,
    BASE_CHANNEL_LABEL,
};

use super::super::camera::AnyCamera;
use super::super::input::Backend;
use super::super::notices::{Desktop, DesktopCall};
use super::*;

const DEADLINE: Duration = Duration::from_secs(60);

fn me() -> ConnectionId {
    ConnectionId::for_test(1)
}

/// What the virtual camera was asked to do. No frame bytes.
#[derive(Default, Debug)]
struct CameraLog {
    opens: u32,
    closes: u32,
    frames: u32,
    open: bool,
}

struct TestCamera {
    path: DevicePath,
    log: Arc<Mutex<CameraLog>>,
}

impl VirtualCamera for TestCamera {
    fn path(&self) -> &DevicePath {
        &self.path
    }
    fn is_loopback(&self) -> bool {
        true
    }
    fn is_open(&self) -> bool {
        self.log.lock().unwrap().open
    }
    fn open(&mut self, _params: &StreamParams) -> Result<(), DeviceError> {
        let mut log = self.log.lock().unwrap();
        log.opens += 1;
        log.open = true;
        Ok(())
    }
    fn write(&mut self, _frame: &[u8]) -> Result<(), DeviceError> {
        self.log.lock().unwrap().frames += 1;
        Ok(())
    }
    fn close(&mut self) {
        let mut log = self.log.lock().unwrap();
        if log.open {
            log.closes += 1;
            log.open = false;
        }
    }
}

/// The receiver's session, and the fake phone cast into it.
struct Phone {
    session: SessionLoop,
    replies: mpsc::Receiver<SignalingMessage>,
    webrtc_tx: mpsc::UnboundedSender<SessionEvent>,
    webrtc_rx: mpsc::UnboundedReceiver<SessionEvent>,
    channels: mpsc::UnboundedReceiver<(ConnectionId, OpenedChannel)>,
    sender: SoundSenderPipeline,
    peer: WebRtcPeer,
    peer_events: mpsc::UnboundedReceiver<WebRtcEvent>,
    /// Ability answers the phone got, in order.
    answers: Vec<AbilityMessage>,
    injector: Arc<FakeInputInjector>,
    desktop: Arc<Mutex<Vec<DesktopCall>>>,
    camera: Arc<Mutex<CameraLog>>,
    opener: Arc<FakeUrlOpener>,
    _base: Option<OpenedChannel>,
}

async fn cast() -> Phone {
    gst::init().expect("GStreamer init");
    for element in ["nicesrc", "sctpenc", "sctpdec"] {
        assert!(
            gst::ElementFactory::find(element).is_some(),
            "the `{element}` GStreamer element is missing"
        );
    }
    let mut session = loop_under_test();
    let injector = Arc::new(FakeInputInjector::default());
    session.phone.input.backend = Backend::Fake(Arc::clone(&injector), true);
    let desktop = Arc::new(Mutex::new(Vec::new()));
    session.phone.notices.desktop = Desktop::Fake(Arc::clone(&desktop));
    let opener = Arc::new(FakeUrlOpener::default());
    session.phone.link.open = open_link_with(Arc::clone(&opener));
    let camera = Arc::new(Mutex::new(CameraLog::default()));
    let log = Arc::clone(&camera);
    session.phone.camera.find = Arc::new(move || {
        Some(AnyCamera(Box::new(TestCamera {
            path: DevicePath::parse("/dev/video42").unwrap(),
            log: Arc::clone(&log),
        })))
    });
    let channels = session.channels_rx.take().unwrap();
    let mut replies = join(&mut session, 1);
    drain(&mut replies);

    let tone = gst::ElementFactory::make("audiotestsrc")
        .property("is-live", true)
        .property("volume", 0.0f64)
        .build()
        .unwrap();
    let sender = SoundSenderPipeline::new(tone).unwrap();
    let (peer_tx, peer_events) = mpsc::unbounded_channel();
    let peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, peer_tx);
    gstreamer::prelude::ElementExt::set_state(sender.webrtcbin(), gst::State::Ready).unwrap();
    let (base, mut base_events) =
        create_data_channel(sender.webrtcbin(), BASE_CHANNEL_LABEL).unwrap();
    sender.start().unwrap();
    let (webrtc_tx, webrtc_rx) = mpsc::unbounded_channel();
    let mut phone = Phone {
        session,
        replies,
        webrtc_tx,
        webrtc_rx,
        channels,
        sender,
        peer,
        peer_events,
        answers: Vec::new(),
        injector,
        desktop,
        camera,
        opener,
        _base: None,
    };
    phone
        .pump(|_| match base_events.try_recv() {
            Some(DataChannelEvent::Open) => Some(()),
            _ => None,
        })
        .await;
    phone._base = Some((base, base_events));
    phone
}

impl Phone {
    fn send(&mut self, message: SignalingMessage) {
        // After the session ended, late ICE from the phone goes nowhere.
        let Some(reply) = self.session.active.first().map(|a| a.reply.clone()) else {
            return;
        };
        self.session
            .handle_message(incoming(message, &reply, me()), &self.webrtc_tx);
    }

    /// Runs signaling, WebRTC events and new channels until `ready` says so.
    async fn pump<T>(&mut self, mut ready: impl FnMut(&mut Phone) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            if let Some(out) = ready(self) {
                return out;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out");
            tokio::select! {
                Some(event) = self.peer_events.recv() => match event {
                    WebRtcEvent::LocalDescription { sdp, .. } => {
                        self.send(SignalingMessage::SdpOffer { sdp });
                    }
                    WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                        self.send(SignalingMessage::IceCandidate {
                            candidate,
                            sdp_mid: None,
                            sdp_mline_index: Some(sdp_mline_index),
                        });
                    }
                    // Once the session is over the link going down is expected.
                    WebRtcEvent::Failed(reason) if !self.session.active.is_empty() => {
                        panic!("the phone failed: {reason}")
                    }
                    _ => {}
                },
                Some((connection, event)) = self.webrtc_rx.recv() => {
                    self.session.handle_webrtc_event(connection, event);
                }
                Some(message) = self.replies.recv() => match message {
                    SignalingMessage::SdpAnswer { sdp } => {
                        self.peer.set_remote_description(SdpKind::Answer, &sdp).unwrap();
                    }
                    SignalingMessage::IceCandidate { candidate, sdp_mline_index, .. } => {
                        self.peer.add_ice_candidate(sdp_mline_index.unwrap_or(0), &candidate);
                    }
                    SignalingMessage::Ability(ability) => self.answers.push(ability),
                    _ => {}
                },
                Some((connection, opened)) = self.channels.recv() => {
                    self.session.handle_channel(connection, opened);
                }
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
    }

    /// Waits for the next ability answer of `kind`.
    async fn answer(&mut self, kind: &str) -> AbilityAction {
        let kind = kind.to_string();
        self.pump(|phone| {
            let at = phone.answers.iter().position(|a| a.kind == kind)?;
            Some(phone.answers.remove(at).action)
        })
        .await
    }

    /// Asks for `ability`, and a person here presses Allow.
    async fn ask_and_allow(&mut self, kind: &str, ability: Ability) {
        self.send(ability_message(kind, AbilityAction::Request));
        let ask = self.session.phone.view_now().ask.clone();
        let ask = ask.unwrap_or_else(|| panic!("no question for {kind}"));
        assert_eq!(ask.ability, ability);
        assert_eq!(ask.connection, me());
        self.session
            .handle_phone_decision(me(), ask.prompt, ability, true);
    }

    /// Opens `label`. `Some` once open at the receiver too, `None` if the
    /// receiver closed it.
    async fn open(&mut self, label: &str) -> Option<(DataChannel, DataChannelEvents)> {
        let (channel, mut events) = create_data_channel(self.sender.webrtcbin(), label).unwrap();
        let opened = self
            .pump(|_| match events.try_recv() {
                Some(DataChannelEvent::Open) => Some(true),
                Some(DataChannelEvent::Closed) => Some(false),
                _ => None,
            })
            .await;
        if !opened {
            return None;
        }
        // Open at the phone; give the receiver's accept rule the time to
        // close it, as it does for a channel it does not let through.
        let closed = self
            .pump_for(Duration::from_millis(1500), |_| {
                matches!(events.try_recv(), Some(DataChannelEvent::Closed)).then_some(())
            })
            .await;
        (closed.is_none() && channel.is_open()).then_some((channel, events))
    }

    /// As [`pump`](Self::pump), giving up after `limit`.
    async fn pump_for<T>(
        &mut self,
        limit: Duration,
        mut ready: impl FnMut(&mut Phone) -> Option<T>,
    ) -> Option<T> {
        let until = std::time::Instant::now() + limit;
        self.pump(|phone| {
            if let Some(out) = ready(phone) {
                return Some(Some(out));
            }
            (std::time::Instant::now() >= until).then_some(None)
        })
        .await
    }

    /// Waits until `events` says the channel closed.
    async fn closed(&mut self, events: &mut DataChannelEvents) {
        self.pump(|_| loop {
            match events.try_recv() {
                Some(DataChannelEvent::Closed) => return Some(()),
                Some(_) => continue,
                None => return None,
            }
        })
        .await;
    }

    fn injected(&self) -> Vec<InputEvent> {
        self.injector.injected()
    }
}

fn ability_message(kind: &str, action: AbilityAction) -> SignalingMessage {
    SignalingMessage::Ability(AbilityMessage::new(kind, action))
}

/// Key 30 (A) pressed or released, as the wire table says.
fn key_a(pressed: bool) -> Vec<u8> {
    vec![0x01, 0, 30, u8::from(pressed)]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn touch_control_granted_plays_and_revoke_releases_and_closes() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(INPUT_CHANNEL_LABEL, Ability::Input)
        .await;
    // Nothing is played before the indicator is drawn.
    phone
        .pump_for(Duration::from_millis(300), |_| None::<()>)
        .await;
    assert!(phone.injected().is_empty());
    let shown = phone.session.phone.view_now().input;
    assert!(shown.is_some_and(|s| !s.drawn), "the indicator must be up");
    // Allowed but not started: a channel opened now is closed.
    assert!(phone.open(INPUT_CHANNEL_LABEL).await.is_none());
    phone.session.phone.input.drawn(me());
    assert_eq!(
        phone.answer(INPUT_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );

    let (channel, mut events) = phone.open(INPUT_CHANNEL_LABEL).await.expect("input opens");
    channel.send(&encode_heartbeat()).unwrap();
    channel.send(&key_a(true)).unwrap();
    phone
        .pump(|p| {
            p.injected()
                .contains(&InputEvent::Key {
                    code: 30,
                    pressed: true,
                })
                .then_some(())
        })
        .await;

    // Stop here: the held key is released, the channel closes, the phone is
    // told.
    phone.session.stop_phone_ability(me(), Ability::Input);
    phone.closed(&mut events).await;
    assert_eq!(phone.answer(INPUT_CHANNEL_LABEL).await, AbilityAction::Stop);
    assert_eq!(
        phone.injected().last(),
        Some(&InputEvent::Key {
            code: 30,
            pressed: false
        }),
        "every key held is released"
    );
    assert!(phone.session.phone.view_now().input.is_none());
    // And the channel cannot be opened again without a new Allow.
    assert!(phone.open(INPUT_CHANNEL_LABEL).await.is_none());
}

/// Consent review: a files offer (or any question the window shows) goes
/// up while a phone controls the computer. Nothing it sends is played
/// until the question is answered, so it cannot click Accept itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_on_screen_holds_touch_control_until_it_is_answered() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(INPUT_CHANNEL_LABEL, Ability::Input)
        .await;
    phone.session.phone.input.drawn(me());
    assert_eq!(
        phone.answer(INPUT_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    let (channel, _events) = phone.open(INPUT_CHANNEL_LABEL).await.expect("input opens");
    channel.send(&encode_heartbeat()).unwrap();

    // The window puts the files offer in its question slot.
    let view = Arc::clone(&phone.session.phone.input.shared.view);
    view.lock().unwrap().question_on_screen = true;
    channel.send(&key_a(true)).unwrap();
    channel.send(&key_a(false)).unwrap();
    let played = phone
        .pump_for(Duration::from_millis(500), |p| {
            (!p.injected().is_empty()).then_some(())
        })
        .await;
    assert!(played.is_none(), "input was played over a question");
    let shown = phone.session.phone.view_now().input;
    assert!(shown.is_some_and(|s| s.paused), "the indicator says paused");

    // Answered: the slot is empty again and control carries on.
    view.lock().unwrap().question_on_screen = false;
    channel.send(&encode_heartbeat()).unwrap();
    channel.send(&key_a(true)).unwrap();
    phone
        .pump(|p| {
            p.injected()
                .contains(&InputEvent::Key {
                    code: 30,
                    pressed: true,
                })
                .then_some(())
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_input_channel_without_a_grant_is_closed() {
    let mut phone = cast().await;
    assert!(phone.open(INPUT_CHANNEL_LABEL).await.is_none());
    assert!(phone.injected().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_end_of_the_session_releases_and_ends_touch_control() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(INPUT_CHANNEL_LABEL, Ability::Input)
        .await;
    phone.session.phone.input.drawn(me());
    assert_eq!(
        phone.answer(INPUT_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    let (channel, events) = phone.open(INPUT_CHANNEL_LABEL).await.unwrap();
    channel.send(&key_a(true)).unwrap();
    phone
        .pump(|p| (!p.injected().is_empty()).then_some(()))
        .await;
    phone.session.tear_down(me(), SessionEndReason::UserStopped);
    // The whole connection goes, so the channel may never see a clean
    // close: what matters is that the key comes up and the grant is gone.
    phone
        .pump(|p| {
            (p.injected().last()
                == Some(&InputEvent::Key {
                    code: 30,
                    pressed: false,
                }))
            .then_some(())
        })
        .await;
    assert!(phone.session.phone.view_now().input.is_none());
    let granted = phone
        .session
        .files
        .rules
        .abilities
        .lock()
        .unwrap()
        .is_granted(&me().to_string(), Ability::Input);
    assert!(!granted, "a grant never outlives the session");
    drop((channel, events));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_malformed_input_message_closes_the_channel_and_ends_the_grant() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(INPUT_CHANNEL_LABEL, Ability::Input)
        .await;
    phone.session.phone.input.drawn(me());
    assert_eq!(
        phone.answer(INPUT_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    let (channel, mut events) = phone.open(INPUT_CHANNEL_LABEL).await.unwrap();
    channel.send(&key_a(true)).unwrap();
    // A pressed flag of 2 is not the protocol.
    channel.send(&[0x01, 0, 31, 2]).unwrap();
    phone.closed(&mut events).await;
    assert_eq!(phone.answer(INPUT_CHANNEL_LABEL).await, AbilityAction::Stop);
    // The backend plays its queue in a task of its own, so the release may
    // come after the answer.
    phone
        .pump(|p| {
            (p.injected().last()
                == Some(&InputEvent::Key {
                    code: 30,
                    pressed: false,
                }))
            .then_some(())
        })
        .await;
}

fn params() -> StreamParams {
    StreamParams::new("h264", 640, 480, 15, 2_000).unwrap()
}

fn frame_messages(n: u8) -> Vec<Vec<u8>> {
    encode_frame(&Frame::new(vec![0, 0, 0, 1, 0x65, n]), 4 * 1024 * 1024)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn camera_link_granted_streams_and_revoke_closes_the_device_and_channel() {
    let mut phone = cast().await;
    phone.send(ability_message(
        CAMERA_CHANNEL_LABEL,
        AbilityAction::Request,
    ));
    let ask = phone.session.phone.view_now().ask.unwrap();
    assert_eq!(ask.device.as_deref(), Some("/dev/video42"));
    // The question says where the picture goes and who can see it.
    assert_eq!(
        ask.device_line().as_deref(),
        Some("It will appear as /dev/video42; any app using that camera will see the phone.")
    );
    phone
        .session
        .handle_phone_decision(me(), ask.prompt, Ability::Camera, true);
    assert_eq!(
        phone.answer(CAMERA_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );

    let (channel, mut events) = phone
        .open(CAMERA_CHANNEL_LABEL)
        .await
        .expect("camera opens");
    channel.send(&encode_start(&params())).unwrap();
    let started = phone
        .pump(|_| match events.try_recv() {
            Some(DataChannelEvent::Message(m)) => Some(read_from_computer(&m).unwrap()),
            _ => None,
        })
        .await;
    assert_eq!(started, FromComputer::Started);
    for n in 0..3 {
        for message in frame_messages(n) {
            channel.send(&message).unwrap();
        }
    }
    let camera = Arc::clone(&phone.camera);
    phone
        .pump(|_| (camera.lock().unwrap().frames >= 3).then_some(()))
        .await;
    assert!(phone.session.phone.view_now().camera.is_some());

    phone.session.stop_phone_ability(me(), Ability::Camera);
    phone.closed(&mut events).await;
    assert_eq!(
        phone.answer(CAMERA_CHANNEL_LABEL).await,
        AbilityAction::Stop
    );
    let log = phone.camera.lock().unwrap();
    assert!(
        !log.open && log.closes == 1,
        "the device is closed: {log:?}"
    );
    drop(log);
    assert!(phone.session.phone.view_now().camera.is_none());
}

/// Consent review: a shared board in room mode hands none of the four to a
/// guest's phone. No question is raised and nothing is opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn room_mode_refuses_touch_control_camera_link_notices_and_pick_up() {
    let mut phone = cast().await;
    phone.session.config.room_mode = true;
    for label in [
        CAMERA_CHANNEL_LABEL,
        INPUT_CHANNEL_LABEL,
        NOTICES_CHANNEL_LABEL,
        LINK_CHANNEL_LABEL,
    ] {
        phone.send(ability_message(label, AbilityAction::Request));
        assert_eq!(
            phone.answer(label).await,
            AbilityAction::Deny {
                reason: AbilityDenyReason::Unsupported
            },
            "{label}"
        );
        assert!(phone.session.phone.view_now().ask.is_none(), "{label}");
    }
    assert_eq!(phone.camera.lock().unwrap().opens, 0);
}

/// Consent review: an answer naming an old question leaves the question on
/// screen alone, for touch control and Camera Link as for notices.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_to_an_old_question_leaves_the_new_one_up() {
    let mut phone = cast().await;
    phone.send(ability_message(
        NOTICES_CHANNEL_LABEL,
        AbilityAction::Request,
    ));
    let old = phone.session.phone.view_now().ask.unwrap().prompt;
    phone
        .session
        .handle_phone_decision(me(), old, Ability::Notices, false);
    assert!(matches!(
        phone.answer(NOTICES_CHANNEL_LABEL).await,
        AbilityAction::Deny { .. }
    ));

    for (label, ability) in [
        (INPUT_CHANNEL_LABEL, Ability::Input),
        (CAMERA_CHANNEL_LABEL, Ability::Camera),
    ] {
        phone.send(ability_message(label, AbilityAction::Request));
        let ask = phone.session.phone.view_now().ask.unwrap();
        phone
            .session
            .handle_phone_decision(me(), old, ability, true);
        assert_eq!(
            phone.session.phone.view_now().ask.map(|a| a.prompt),
            Some(ask.prompt),
            "{label}: an old answer took the question down"
        );
        phone
            .session
            .handle_phone_decision(me(), ask.prompt, ability, false);
        assert!(matches!(
            phone.answer(label).await,
            AbilityAction::Deny { .. }
        ));
    }
}

/// Consent review: Allow pressed before the phone's offer reaches the
/// pipeline. The accept rule built at the offer must still see the grant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_made_before_the_offer_lets_the_channel_through() {
    let mut session = loop_under_test();
    session.phone.input.backend = Backend::Fake(Arc::new(FakeInputInjector::default()), true);
    let log = Arc::new(Mutex::new(CameraLog::default()));
    session.phone.camera.find = Arc::new(move || {
        Some(AnyCamera(Box::new(TestCamera {
            path: DevicePath::parse("/dev/video42").unwrap(),
            log: Arc::clone(&log),
        })))
    });
    let mut replies = join(&mut session, 1);
    drain(&mut replies);
    let (webrtc_tx, _webrtc_rx) = mpsc::unbounded_channel();
    let reply = session.active.first().unwrap().reply.clone();
    for (label, ability) in [
        (INPUT_CHANNEL_LABEL, Ability::Input),
        (CAMERA_CHANNEL_LABEL, Ability::Camera),
    ] {
        let request = ability_message(label, AbilityAction::Request);
        session.handle_message(incoming(request, &reply, me()), &webrtc_tx);
        let ask = session.phone.view_now().ask.unwrap();
        session.handle_phone_decision(me(), ask.prompt, ability, true);
        if ability == Ability::Input {
            session.phone.input.drawn(me());
        }
        let granted = tokio::time::timeout(DEADLINE, async {
            loop {
                if let Some(SignalingMessage::Ability(a)) = replies.recv().await {
                    if a.kind == label {
                        return a.action;
                    }
                }
            }
        })
        .await
        .expect("an answer");
        assert_eq!(granted, AbilityAction::Grant, "{label}");
    }
    // Only now does the offer build the accept rule.
    let flags = session.phone_flags(me());
    assert!(flags.allows(INPUT_CHANNEL_LABEL), "input");
    assert!(flags.allows(CAMERA_CHANNEL_LABEL), "camera");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_channel_without_a_grant_is_closed_and_opens_nothing() {
    let mut phone = cast().await;
    assert!(phone.open(CAMERA_CHANNEL_LABEL).await.is_none());
    assert_eq!(phone.camera.lock().unwrap().opens, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frame_before_start_closes_the_camera_channel() {
    let mut phone = cast().await;
    phone.send(ability_message(
        CAMERA_CHANNEL_LABEL,
        AbilityAction::Request,
    ));
    let ask = phone.session.phone.view_now().ask.unwrap();
    phone
        .session
        .handle_phone_decision(me(), ask.prompt, Ability::Camera, true);
    assert_eq!(
        phone.answer(CAMERA_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    let (channel, mut events) = phone.open(CAMERA_CHANNEL_LABEL).await.unwrap();
    for message in frame_messages(1) {
        channel.send(&message).unwrap();
    }
    phone.closed(&mut events).await;
    assert_eq!(phone.camera.lock().unwrap().frames, 0);
}

fn notice(id: &str) -> Vec<u8> {
    let raw = RawNotice {
        id: id.into(),
        app_id: "com.example.chat".into(),
        app_label: "Chat".into(),
        title: "Hello".into(),
        body: "A test notice".into(),
        posted_at_ms: 1_766_448_000_000,
    };
    encode_post(&sanitize(&raw).unwrap()).unwrap()
}

fn shows(desktop: &Mutex<Vec<DesktopCall>>) -> usize {
    desktop
        .lock()
        .unwrap()
        .iter()
        .filter(|c| matches!(c, DesktopCall::Show { .. }))
        .count()
}

fn closes(desktop: &Mutex<Vec<DesktopCall>>) -> usize {
    desktop
        .lock()
        .unwrap()
        .iter()
        .filter(|c| matches!(c, DesktopCall::Withdraw { .. }))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notices_need_allow_and_the_switch_and_revoke_takes_them_down() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(NOTICES_CHANNEL_LABEL, Ability::Notices)
        .await;
    assert_eq!(
        phone.answer(NOTICES_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    let (channel, mut events) = phone
        .open(NOTICES_CHANNEL_LABEL)
        .await
        .expect("notices open");

    // The switch is off: nothing is shown.
    channel.send(&notice("n1")).unwrap();
    phone
        .pump_for(Duration::from_millis(500), |_| None::<()>)
        .await;
    assert_eq!(shows(&phone.desktop), 0);
    let peer = phone.session.phone.view_now().notices;
    assert!(peer.len() == 1 && !peer[0].show);

    phone.session.phone.notices.set_show(me(), true);
    channel.send(&notice("n2")).unwrap();
    let desktop = Arc::clone(&phone.desktop);
    phone.pump(|_| (shows(&desktop) == 1).then_some(())).await;
    {
        let calls = phone.desktop.lock().unwrap();
        let DesktopCall::Show {
            app_name, summary, ..
        } = &calls[0]
        else {
            panic!("a notice is shown");
        };
        assert_eq!(app_name, "Guest (OpenPlay)", "with the phone's name");
        assert_eq!(summary, "Chat: Hello");
    }

    phone.session.stop_phone_ability(me(), Ability::Notices);
    phone.closed(&mut events).await;
    assert_eq!(
        phone.answer(NOTICES_CHANNEL_LABEL).await,
        AbilityAction::Stop
    );
    let desktop = Arc::clone(&phone.desktop);
    phone.pump(|_| (closes(&desktop) == 1).then_some(())).await;
    assert!(phone.session.phone.view_now().notices.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_notices_channel_without_a_grant_is_closed() {
    let mut phone = cast().await;
    assert!(phone.open(NOTICES_CHANNEL_LABEL).await.is_none());
    assert_eq!(shows(&phone.desktop), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_end_of_the_session_ends_a_grant_with_no_channel_open() {
    let mut phone = cast().await;
    phone
        .ask_and_allow(INPUT_CHANNEL_LABEL, Ability::Input)
        .await;
    phone.session.phone.input.drawn(me());
    assert_eq!(
        phone.answer(INPUT_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    phone.send(ability_message(
        CAMERA_CHANNEL_LABEL,
        AbilityAction::Request,
    ));
    let ask = phone.session.phone.view_now().ask.unwrap();
    phone
        .session
        .handle_phone_decision(me(), ask.prompt, Ability::Camera, true);
    assert_eq!(
        phone.answer(CAMERA_CHANNEL_LABEL).await,
        AbilityAction::Grant
    );
    assert!(phone.session.phone.view_now().input.is_some());

    phone.session.tear_down(me(), SessionEndReason::UserStopped);
    let view = phone.session.phone.view_now();
    assert!(view.input.is_none() && view.camera.is_none() && view.ask.is_none());
    let abilities = phone.session.files.rules.abilities.lock().unwrap();
    for ability in [Ability::Input, Ability::Camera] {
        assert!(
            !abilities.is_granted(&me().to_string(), ability),
            "{ability:?} outlived the session"
        );
    }
}

/// Sends one link message. A channel that is still busy with the message
/// before is tried again, as `Outbox` does in the app.
async fn say(channel: &DataChannel, message: &[u8]) {
    let mut outbox = Outbox::new();
    outbox.queue([message.to_vec()]);
    let sent = async {
        while !outbox.is_empty() {
            assert_ne!(outbox.flush(channel), Flush::Closed);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let sent = tokio::time::timeout(DEADLINE, sent).await;
    sent.expect("the message leaves");
}

impl Phone {
    /// Pick Up asked for, allowed, and its channel open.
    async fn pick_up(&mut self) -> (DataChannel, DataChannelEvents) {
        self.ask_and_allow(LINK_CHANNEL_LABEL, Ability::Link).await;
        assert_eq!(self.answer(LINK_CHANNEL_LABEL).await, AbilityAction::Grant);
        self.open(LINK_CHANNEL_LABEL).await.expect("link opens")
    }

    /// Waits for a link to be put to the person here.
    async fn shown_link(&mut self) -> super::super::LinkShown {
        self.pump(|p| p.session.phone.view_now().link.clone()).await
    }

    async fn noted(&mut self, words: &str) {
        let words = words.to_string();
        self.pump(|p| {
            let note = p.session.phone.view_now().note;
            note.is_some_and(|n| n.contains(&words)).then_some(())
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_crosses_the_link_channel_both_ways_and_opens_only_after_open() {
    let mut phone = cast().await;
    let (channel, mut events) = phone.pick_up().await;

    // 1. From the device: shown with its host, and nothing opened.
    say(&channel, b"https://example.org/a?b=1").await;
    let shown = phone.shown_link().await;
    assert_eq!(shown.sender_name, "Guest");
    assert_eq!(shown.offer.host, "example.org");
    assert_eq!(shown.offer.url, "https://example.org/a?b=1");
    assert!(!format!("{:?}", phone.session.phone.view_now()).contains("example"));

    // 2. A second one while it waits is dropped; the first stays.
    say(&channel, b"https://two.example/").await;
    phone.noted("one is waiting already").await;
    assert_eq!(phone.shown_link().await, shown);
    assert!(phone.opener.opened().is_empty(), "opened without Open");

    // 3. Open opens that one link, once.
    let id = shown.offer.id;
    phone.session.phone.link.answer(me(), id, true);
    phone.session.phone.link.answer(me(), id, true);
    phone.noted("handed to the browser").await;
    let opened: Vec<String> = phone
        .opener
        .opened()
        .iter()
        .map(|u| u.to_string())
        .collect();
    assert_eq!(opened, ["https://example.org/a?b=1"]);
    assert!(phone.session.phone.view_now().link.is_none());

    // 4. Dismiss opens nothing.
    say(&channel, b"https://three.example/").await;
    let id = phone.shown_link().await.offer.id;
    phone.session.phone.link.answer(me(), id, false);
    assert!(phone.session.phone.view_now().link.is_none());

    // 5. From here to the device: one message, the link's own text.
    let link = validate_link("https://EXAMPLE.org/back").unwrap();
    phone.session.phone.link.send(me(), link);
    let got = phone
        .pump(|_| match events.try_recv() {
            Some(DataChannelEvent::Message(m)) => Some(m),
            _ => None,
        })
        .await;
    assert_eq!(&got[..], b"https://example.org/back");

    // 6. Stop here takes a waiting link down with it, tells the device,
    //    closes the channel, and stands for the rest of the cast.
    say(&channel, b"https://four.example/").await;
    let id = phone.shown_link().await.offer.id;
    phone.session.stop_phone_ability(me(), Ability::Link);
    let view = phone.session.phone.view_now();
    assert!(view.link.is_none() && view.links.is_empty());
    phone.session.phone.link.answer(me(), id, true);
    phone.closed(&mut events).await;
    assert_eq!(phone.answer(LINK_CHANNEL_LABEL).await, AbilityAction::Stop);
    assert_eq!(phone.opener.opened().len(), 1);
    phone.send(ability_message(LINK_CHANNEL_LABEL, AbilityAction::Request));
    assert_eq!(
        phone.answer(LINK_CHANNEL_LABEL).await,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Denied
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_channel_without_allow_is_closed_and_a_deny_stands() {
    let mut phone = cast().await;
    assert!(phone.open(LINK_CHANNEL_LABEL).await.is_none());
    phone.send(ability_message(LINK_CHANNEL_LABEL, AbilityAction::Request));
    let ask = phone.session.phone.view_now().ask.unwrap();
    assert_eq!(ask.question(), "Send web links to and from this device?");
    // A question for another ability is on screen: that one is busy.
    phone.send(ability_message(
        NOTICES_CHANNEL_LABEL,
        AbilityAction::Request,
    ));
    assert_eq!(
        phone.answer(NOTICES_CHANNEL_LABEL).await,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Busy
        }
    );
    phone
        .session
        .handle_phone_decision(me(), ask.prompt, Ability::Link, false);
    for _ in 0..2 {
        assert_eq!(
            phone.answer(LINK_CHANNEL_LABEL).await,
            AbilityAction::Deny {
                reason: AbilityDenyReason::Denied
            }
        );
        // Asked again: refused with no new question.
        phone.send(ability_message(LINK_CHANNEL_LABEL, AbilityAction::Request));
        assert!(phone.session.phone.view_now().ask.is_none());
    }
    // The accept rule itself, not a second channel: `webrtcbin` may never
    // report one that reuses a refused channel's stream (`data_channel.rs`).
    assert!(!phone.session.phone_flags(me()).allows(LINK_CHANNEL_LABEL));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hostile_links_raise_no_prompt_and_close_the_link_channel() {
    let mut phone = cast().await;
    let (channel, mut events) = phone.pick_up().await;
    // Every kind of refused link is in `openplay-abilities/tests/link.rs`.
    for bad in [
        "file:///etc/passwd",
        "https://good.com@evil.com/",
        "https://example.org/\u{202E}gpj",
    ] {
        say(&channel, bad.as_bytes()).await;
    }
    phone
        .pump(|p| {
            let view = p.session.phone.view_now();
            assert!(view.link.is_none(), "a hostile link was shown");
            view.links.is_empty().then_some(())
        })
        .await;
    phone.closed(&mut events).await;
    assert_eq!(phone.answer(LINK_CHANNEL_LABEL).await, AbilityAction::Stop);
    phone.send(ability_message(LINK_CHANNEL_LABEL, AbilityAction::Request));
    assert_eq!(
        phone.answer(LINK_CHANNEL_LABEL).await,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Denied
        }
    );
    assert!(phone.opener.opened().is_empty());
}

/// A device cannot hold the one question by sending link after link: three
/// dismissed in a row stop it for the cast. One that was opened starts the
/// count again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_links_dismissed_in_a_row_stop_pick_up_for_the_cast() {
    let mut phone = cast().await;
    let (channel, mut events) = phone.pick_up().await;
    // Not over the rate limit: 5 links in 10 seconds.
    for (n, open) in [false, true, false, false, false].into_iter().enumerate() {
        say(&channel, format!("https://example.org/{n}").as_bytes()).await;
        let id = phone.shown_link().await.offer.id;
        assert_eq!(phone.session.phone.view_now().links.len(), 1, "after {n}");
        phone.session.answer_link(me(), id, open);
    }
    assert!(phone.session.phone.view_now().links.is_empty());
    phone.closed(&mut events).await;
    assert_eq!(phone.answer(LINK_CHANNEL_LABEL).await, AbilityAction::Stop);
    phone.send(ability_message(LINK_CHANNEL_LABEL, AbilityAction::Request));
    assert_eq!(
        phone.answer(LINK_CHANNEL_LABEL).await,
        AbilityAction::Deny {
            reason: AbilityDenyReason::Denied
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_end_of_the_session_withdraws_a_waiting_link() {
    let mut phone = cast().await;
    // As if it came through a relay: the question on the link must know.
    phone.session.active[0].via_relay = true;
    let (channel, _events) = phone.pick_up().await;
    say(&channel, b"https://example.org/").await;
    let shown = phone.shown_link().await;
    assert!(shown.via_internet);
    let id = shown.offer.id;
    phone.session.tear_down(me(), SessionEndReason::UserStopped);
    let view = phone.session.phone.view_now();
    assert!(view.link.is_none() && view.links.is_empty() && view.ask.is_none());
    phone.session.phone.link.answer(me(), id, true);
    phone
        .pump_for(Duration::from_millis(300), |_| None::<()>)
        .await;
    assert!(phone.opener.opened().is_empty());
}
