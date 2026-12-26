//! Camera Link (#191), receiving side: "Use this device's camera as this
//! computer's webcam?", the `camera` data channel, and the H.264 it carries
//! decoded into a virtual camera (Linux only).
//!
//! The rules are `openplay_abilities::camera_link::CameraLink`'s: one phone at
//! a time, Allow first, and frames only while the grant stands.
//!
//! The camera is one OpenPlay offers to the desktop's camera service
//! (PipeWire) while the phone streams: it needs no root and no kernel module,
//! and is gone when the stream ends. Only where that is missing, an existing `/dev/video<N>` that sysfs
//! shows is a v4l2loopback device is used, and the question names it, so
//! Allow is the person's choice of that device. The "camera is on" indicator
//! follows `CameraLink::indicator`, which is on whenever the device is open.
//!
//! No frame is logged or kept.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use openplay_abilities::camera_link::{
    encode_started, encode_stop, CameraLink, CameraReader, CameraState, DecideResult, DeviceError,
    DevicePath, DevicePolicy, FrameError, FromPhone, Indicator, StopCode, StopReason, StreamParams,
    VirtualCamera, WatchdogConfig, CAMERA_CHANNEL_LABEL,
};
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::Channel;
use openplay_abilities::{Abilities, Ability, PromptId};
use openplay_pipeline::OpenedChannel;
use openplay_protocol::{AbilityAction, AbilityDenyReason};

use super::abilities::{
    answer, clear_ask, edit_view, grant_key, millis_since, take_ask, CameraShown, PhoneAsk,
    SharedPhoneView,
};
use super::files::Frames;
use super::*;

/// How often a running stream is checked for a stall.
const TICK: Duration = Duration::from_millis(250);

/// Any virtual camera, behind one type.
pub(super) struct AnyCamera(pub(super) Box<dyn VirtualCamera + Send>);

impl VirtualCamera for AnyCamera {
    fn path(&self) -> &DevicePath {
        self.0.path()
    }
    fn is_loopback(&self) -> bool {
        self.0.is_loopback()
    }
    fn is_open(&self) -> bool {
        self.0.is_open()
    }
    fn open(&mut self, params: &StreamParams) -> Result<(), DeviceError> {
        self.0.open(params)
    }
    fn write(&mut self, frame: &[u8]) -> Result<(), DeviceError> {
        self.0.write(frame)
    }
    fn close(&mut self) {
        self.0.close();
    }
}

/// Finds the virtual camera to offer, if this system has one.
pub(super) type FindCamera = Arc<dyn Fn() -> Option<AnyCamera> + Send + Sync>;

/// The system's, on Linux: a PipeWire camera made for the stream, else the
/// lowest-numbered v4l2loopback device.
fn system_camera() -> FindCamera {
    #[cfg(target_os = "linux")]
    return Arc::new(|| {
        if openplay_pipeline::CameraLinkPipeline::desktop_available() {
            return Some(AnyCamera(Box::new(DesktopCamera {
                path: DevicePath::desktop(),
                pipeline: None,
            })));
        }
        let path = openplay_abilities::platform::loopback_devices()
            .into_iter()
            .next()?;
        Some(AnyCamera(Box::new(LoopbackCamera {
            path,
            pipeline: None,
        })))
    });
    #[cfg(not(target_os = "linux"))]
    Arc::new(|| None)
}

/// Hands one access unit to an open camera's pipeline.
#[cfg(target_os = "linux")]
fn push(
    pipeline: Option<&openplay_pipeline::CameraLinkPipeline>,
    frame: &[u8],
) -> Result<(), DeviceError> {
    let pipeline = pipeline.ok_or(DeviceError::Io)?;
    if pipeline.failed() {
        return Err(DeviceError::Io);
    }
    pipeline.push(frame).map_err(|_| DeviceError::Io)
}

/// A PipeWire camera that exists while it is open.
#[cfg(target_os = "linux")]
struct DesktopCamera {
    path: DevicePath,
    pipeline: Option<openplay_pipeline::CameraLinkPipeline>,
}

#[cfg(target_os = "linux")]
impl VirtualCamera for DesktopCamera {
    fn path(&self) -> &DevicePath {
        &self.path
    }
    /// OpenPlay makes it: it is never a real webcam.
    fn is_loopback(&self) -> bool {
        true
    }
    fn is_open(&self) -> bool {
        self.pipeline.is_some()
    }
    fn open(&mut self, params: &StreamParams) -> Result<(), DeviceError> {
        if self.pipeline.is_some() {
            return Err(DeviceError::AlreadyOpen);
        }
        let pipeline = openplay_pipeline::CameraLinkPipeline::desktop(
            self.path.as_str(),
            params.width(),
            params.height(),
            params.fps(),
        )
        .map_err(|e| {
            warn!("Could not offer the camera to the desktop: {e:#}");
            DeviceError::Io
        })?;
        self.pipeline = Some(pipeline);
        Ok(())
    }
    fn write(&mut self, frame: &[u8]) -> Result<(), DeviceError> {
        push(self.pipeline.as_ref(), frame)
    }
    fn close(&mut self) {
        // Dropping it takes the camera away from every app.
        self.pipeline = None;
    }
}

/// A v4l2loopback device, fed by a decode pipeline while open.
#[cfg(target_os = "linux")]
struct LoopbackCamera {
    path: DevicePath,
    pipeline: Option<openplay_pipeline::CameraLinkPipeline>,
}

#[cfg(target_os = "linux")]
impl VirtualCamera for LoopbackCamera {
    fn path(&self) -> &DevicePath {
        &self.path
    }
    /// Asked again right before opening, from sysfs and the node itself.
    fn is_loopback(&self) -> bool {
        openplay_abilities::platform::is_v4l2loopback(&self.path)
    }
    fn is_open(&self) -> bool {
        self.pipeline.is_some()
    }
    fn open(&mut self, params: &StreamParams) -> Result<(), DeviceError> {
        if self.pipeline.is_some() {
            return Err(DeviceError::AlreadyOpen);
        }
        let pipeline = openplay_pipeline::CameraLinkPipeline::v4l2loopback(
            self.path.as_str(),
            params.width(),
            params.height(),
            params.fps(),
        )
        .map_err(|e| {
            warn!("Could not open the virtual camera: {e:#}");
            DeviceError::Io
        })?;
        self.pipeline = Some(pipeline);
        Ok(())
    }
    fn write(&mut self, frame: &[u8]) -> Result<(), DeviceError> {
        push(self.pipeline.as_ref(), frame)
    }
    fn close(&mut self) {
        // Dropping it stops the pipeline and lets go of the device.
        self.pipeline = None;
    }
}

struct Owner {
    connection: ConnectionId,
    reply: ConnectionHandle,
    granted: bool,
    answered: bool,
    /// Dropping it stops the `camera` channel's task, which closes it.
    channel: Option<mpsc::UnboundedSender<()>>,
}

pub(super) struct CameraHubState {
    link: Option<CameraLink<AnyCamera>>,
    owner: Option<Owner>,
    flags: HashMap<ConnectionId, Arc<AtomicBool>>,
}

pub(super) struct CameraShared {
    state: Mutex<CameraHubState>,
    rules: Arc<files::Rules>,
    view: SharedPhoneView,
    started: Instant,
}

impl CameraShared {
    fn now(&self) -> Millis {
        millis_since(self.started)
    }

    /// Runs `f` with the session and the grants (in that lock order), then
    /// brings the screen and the device up to date.
    fn with<T>(
        &self,
        f: impl FnOnce(&mut CameraHubState, &mut Abilities, Millis) -> T,
    ) -> Option<T> {
        let mut state = self.state.lock().ok()?;
        let out = {
            let mut abilities = self.rules.abilities.lock().ok()?;
            f(&mut state, &mut abilities, self.now())
        };
        self.reconcile(&mut state);
        Some(out)
    }

    fn reconcile(&self, state: &mut CameraHubState) {
        let over = state
            .link
            .as_ref()
            .is_none_or(|link| matches!(link.state(), CameraState::Idle | CameraState::Stopped(_)));
        if over {
            if let Some(owner) = state.owner.take() {
                if let Some(flag) = state.flags.get(&owner.connection) {
                    flag.store(false, Ordering::SeqCst);
                }
                if owner.granted {
                    answer(&owner.reply, CAMERA_CHANNEL_LABEL, AbilityAction::Stop);
                } else if !owner.answered {
                    answer(
                        &owner.reply,
                        CAMERA_CHANNEL_LABEL,
                        AbilityAction::Deny {
                            reason: AbilityDenyReason::Other,
                        },
                    );
                }
                if let Some(why) = state.link.as_ref().and_then(|l| match l.state() {
                    CameraState::Stopped(why) => Some(why),
                    _ => None,
                }) {
                    debug!(?why, "Camera Link ended");
                }
                clear_ask(&self.view, owner.connection, Ability::Camera);
                drop(owner.channel);
            }
            state.link = None;
        }
        let shown = state
            .owner
            .as_ref()
            .zip(state.link.as_ref())
            .and_then(|(owner, link)| match link.indicator() {
                Indicator::On { text } => Some(CameraShown {
                    connection: owner.connection,
                    text,
                }),
                Indicator::Off => None,
            });
        edit_view(&self.view, |view| view.camera = shown);
    }
}

/// Everything the session loop holds for Camera Link.
pub(super) struct CameraHub {
    pub(super) shared: Arc<CameraShared>,
    pub(super) find: FindCamera,
}

impl CameraHub {
    pub(super) fn new(rules: Arc<files::Rules>, view: SharedPhoneView) -> Self {
        Self {
            shared: Arc::new(CameraShared {
                state: Mutex::new(CameraHubState {
                    link: None,
                    owner: None,
                    flags: HashMap::new(),
                }),
                rules,
                view,
                started: Instant::now(),
            }),
            find: system_camera(),
        }
    }

    pub(super) fn flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        self.shared
            .state
            .lock()
            .map(|mut s| Arc::clone(s.flags.entry(connection).or_default()))
            .unwrap_or_default()
    }

    /// A `camera` ability message from an approved session.
    pub(super) fn on_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        action: AbilityAction,
        room_mode: bool,
        via_internet: bool,
    ) {
        let deny = |reason| answer(reply, CAMERA_CHANNEL_LABEL, AbilityAction::Deny { reason });
        match action {
            AbilityAction::Request => {
                // A shared board does not hand its webcam to a guest's phone.
                if room_mode {
                    deny(AbilityDenyReason::Unsupported);
                    return;
                }
                let key = grant_key(connection);
                let find = Arc::clone(&self.find);
                let asked = self.shared.with(|state, abilities, _| {
                    if state.owner.is_some() {
                        return Err(AbilityDenyReason::Busy);
                    }
                    let Some(camera) = find() else {
                        return Err(AbilityDenyReason::Unsupported);
                    };
                    let device = camera.path().as_str().to_string();
                    let policy = DevicePolicy::chosen(camera.path().clone());
                    let mut link = CameraLink::new(camera, policy, WatchdogConfig::default());
                    let prompt = link.ask(abilities, &key, name).map_err(|e| match e {
                        openplay_abilities::camera_link::AskError::Busy => AbilityDenyReason::Busy,
                        _ => AbilityDenyReason::Other,
                    })?;
                    state.link = Some(link);
                    state.owner = Some(Owner {
                        connection,
                        reply: reply.clone(),
                        granted: false,
                        answered: false,
                        channel: None,
                    });
                    Ok((prompt, device))
                });
                match asked {
                    Some(Ok((prompt, device))) => {
                        info!(%connection, "Sender asks to be the webcam; asking the user");
                        edit_view(&self.shared.view, |view| {
                            view.ask = Some(PhoneAsk {
                                connection,
                                sender_name: name.to_string(),
                                prompt,
                                ability: Ability::Camera,
                                device: Some(device),
                                via_internet,
                            });
                        });
                    }
                    Some(Err(AbilityDenyReason::Unsupported)) => {
                        edit_view(&self.shared.view, |view| {
                            view.note = Some(
                                "A device asked to be the webcam, but this computer has no \
                                 virtual camera (install gstreamer1.0-pipewire)."
                                    .to_string(),
                            );
                        });
                        deny(AbilityDenyReason::Unsupported);
                    }
                    Some(Err(reason)) => deny(reason),
                    None => deny(AbilityDenyReason::Other),
                }
            }
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped Camera Link");
                self.stop(connection);
            }
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    /// The person answered the camera question.
    pub(super) fn decide(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        prompt: PromptId,
        allow: bool,
    ) {
        if !take_ask(&self.shared.view, connection, Ability::Camera, prompt) {
            return;
        }
        self.shared.with(|state, abilities, _| {
            if state
                .owner
                .as_ref()
                .is_none_or(|o| o.connection != connection)
            {
                return;
            }
            let Some(link) = state.link.as_mut() else {
                return;
            };
            match link.decide(abilities, prompt, allow) {
                DecideResult::Allowed => {
                    info!(%connection, "User allowed Camera Link");
                    // Made here if the offer (and its accept rule) comes later.
                    let flag = state.flags.entry(connection).or_default();
                    flag.store(true, Ordering::SeqCst);
                    if let Some(owner) = state.owner.as_mut() {
                        owner.granted = true;
                    }
                    answer(reply, CAMERA_CHANNEL_LABEL, AbilityAction::Grant);
                }
                DecideResult::Denied => {
                    info!(%connection, "User did not allow Camera Link");
                    if let Some(owner) = state.owner.as_mut() {
                        owner.answered = true;
                    }
                    answer(
                        reply,
                        CAMERA_CHANNEL_LABEL,
                        AbilityAction::Deny {
                            reason: AbilityDenyReason::Denied,
                        },
                    );
                }
                DecideResult::Stale => {}
            }
        });
    }

    fn stop(&mut self, connection: ConnectionId) {
        self.shared.with(|state, abilities, _| {
            if state
                .owner
                .as_ref()
                .is_some_and(|o| o.connection == connection)
            {
                if let Some(link) = state.link.as_mut() {
                    link.stop(abilities, &grant_key(connection));
                }
            }
        });
    }

    /// Stop pressed here.
    pub(super) fn stop_here(&mut self, connection: ConnectionId) {
        info!(%connection, "User stopped Camera Link");
        self.stop(connection);
    }

    /// A data channel labelled `camera`, let through by the accept rule.
    pub(super) fn on_channel(&mut self, connection: ConnectionId, opened: OpenedChannel) {
        let (channel, events) = opened;
        let (stop_tx, stop) = mpsc::unbounded_channel();
        let admitted = self.shared.with(|state, abilities, _| {
            let owner = state
                .owner
                .as_mut()
                .filter(|o| o.connection == connection)?;
            let open = owner.channel.as_ref().is_some_and(|c| !c.is_closed());
            if !owner.granted
                || open
                || !abilities.is_granted(&grant_key(connection), Ability::Camera)
            {
                return None;
            }
            owner.channel = Some(stop_tx);
            Some(())
        });
        if admitted.flatten().is_none() {
            channel.close();
            return;
        }
        let task = CameraTask {
            shared: Arc::clone(&self.shared),
            connection,
        };
        let closer = channel.clone();
        tokio::spawn(task.run(channel, events, stop, move || closer.close()));
    }

    /// On the liveness tick: a stream that went quiet ends.
    pub(super) fn tick(&mut self) {
        self.shared.with(|state, abilities, now| {
            if let Some(link) = state.link.as_mut() {
                link.tick(abilities, now);
            }
        });
    }

    /// The session of `connection` is over.
    pub(super) fn end(&mut self, connection: ConnectionId) {
        self.shared.with(|state, abilities, _| {
            if state
                .owner
                .as_ref()
                .is_some_and(|o| o.connection == connection)
            {
                if let Some(link) = state.link.as_mut() {
                    link.end_session(abilities, &grant_key(connection));
                }
            }
            if let Some(flag) = state.flags.remove(&connection) {
                flag.store(false, Ordering::SeqCst);
            }
        });
    }
}

/// What one message did, for the channel's task.
enum Step {
    Carry,
    /// Tell the phone, then close.
    Stop(StopCode),
    /// Close without a word: it did not keep to the protocol.
    Close,
}

/// One `camera` channel, from when it opens until it closes.
pub(super) struct CameraTask {
    pub(super) shared: Arc<CameraShared>,
    pub(super) connection: ConnectionId,
}

impl CameraTask {
    fn on_message(&self, message: FromPhone) -> Step {
        let key = grant_key(self.connection);
        let step = self.shared.with(|state, abilities, now| {
            let Some(link) = state.link.as_mut() else {
                return Step::Close;
            };
            match message {
                FromPhone::Nothing => Step::Carry,
                FromPhone::Start(request) => {
                    // One start per channel.
                    if link.state() != CameraState::Allowed {
                        return Step::Close;
                    }
                    let Ok(params) = request.params() else {
                        link.stop(abilities, &key);
                        return Step::Stop(StopCode::BadParams);
                    };
                    match link.start(abilities, &key, params, now) {
                        Ok(()) => {
                            info!("Camera Link is streaming");
                            Step::Carry
                        }
                        Err(openplay_abilities::camera_link::StartError::NotAllowed) => {
                            Step::Stop(StopCode::NotAllowed)
                        }
                        Err(openplay_abilities::camera_link::StartError::Device(_)) => {
                            Step::Stop(StopCode::DeviceFailed)
                        }
                    }
                }
                FromPhone::Frame(frame) => match link.on_frame(abilities, &key, frame, now) {
                    Ok(()) => {
                        link.pump(abilities);
                        match link.state() {
                            CameraState::Stopped(why) => Step::Stop(StopCode::for_reason(why)),
                            _ => Step::Carry,
                        }
                    }
                    Err(FrameError::Refused(_)) => Step::Carry,
                    Err(FrameError::Ended(why)) => Step::Stop(StopCode::for_reason(why)),
                    Err(FrameError::NotStreaming | FrameError::NotOwner) => Step::Close,
                },
                // The phone's stop is always obeyed.
                FromPhone::Stop(_) => {
                    link.stop(abilities, &key);
                    Step::Close
                }
            }
        });
        step.unwrap_or(Step::Close)
    }

    pub(super) async fn run<C: Channel, F: Frames>(
        self,
        channel: C,
        mut frames: F,
        mut stop: mpsc::UnboundedReceiver<()>,
        close: impl Fn(),
    ) {
        let mut reader = CameraReader::new(WatchdogConfig::default().max_frame_bytes);
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut streaming = false;
        let closed_by_peer = loop {
            let step = tokio::select! {
                biased;
                _ = stop.recv() => {
                    let _ = channel.send(&encode_stop(StopCode::Stopped));
                    break false;
                }
                frame = frames.next() => {
                    let Some(frame) = frame else { break true };
                    match reader.read(&frame) {
                        Ok(message) => self.on_message(message),
                        Err(_) => Step::Close,
                    }
                }
                _ = tick.tick() => {
                    let stalled = self.shared.with(|state, abilities, now| {
                        state.link.as_mut().is_some_and(|l| l.tick(abilities, now))
                    });
                    if stalled == Some(true) {
                        Step::Stop(StopCode::for_reason(StopReason::Stalled))
                    } else {
                        Step::Carry
                    }
                }
            };
            match step {
                Step::Carry => {
                    let now_streaming = self.shared.state.lock().is_ok_and(|s| {
                        s.link
                            .as_ref()
                            .is_some_and(|l| l.state() == CameraState::Streaming)
                    });
                    if now_streaming && !streaming {
                        streaming = true;
                        let _ = channel.send(&encode_started());
                    }
                }
                Step::Stop(code) => {
                    let _ = channel.send(&encode_stop(code));
                    break false;
                }
                Step::Close => break false,
            }
        };
        if !closed_by_peer {
            close();
        }
        // The channel is the stream: when it ends, so does the session.
        let key = grant_key(self.connection);
        self.shared.with(|state, abilities, _| {
            if let Some(link) = state.link.as_mut() {
                link.stop(abilities, &key);
            }
        });
    }
}
