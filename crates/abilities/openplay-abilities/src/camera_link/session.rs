//! The one camera session and its state machine. Pure: no clock of its own
//! (calls that need time are given `now`), no network, no disk.

use thiserror::Error;

use super::device::{DeviceError, DevicePolicy, VirtualCamera};
use super::params::{ParamError, StreamParams};
use super::queue::{Frame, FrameQueue, FrameRefused, Watchdog, WatchdogConfig};
use crate::input::Millis;
use crate::{Abilities, Ability, Outcome, PromptId, RequestError, Scope};

/// Frames held between the phone and the device.
const QUEUE_FRAMES: usize = 8;

/// Why a session ended. After any of these the device is closed and the grant
/// is gone; a new `ask` starts again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The person pressed Deny.
    Denied,
    /// Stop on either device.
    Stopped,
    /// The phone left, the session ended, or the phone was forgotten.
    SessionEnded,
    /// The grant disappeared while streaming.
    Revoked,
    /// No frame for the watchdog's stall limit.
    Stalled,
    /// Too many bad frames in a row.
    Misbehaving,
    /// The device refused to open, or a write failed.
    DeviceFailed,
}

/// Where the one camera session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraState {
    Idle,
    /// A prompt is on screen. No frame is accepted.
    Asked,
    /// A person said yes; the device is not open yet.
    Allowed,
    Streaming,
    Stopped(StopReason),
}

/// What the window must show. [`Indicator::On`] means the camera is running:
/// show it for as long as it is, on every window of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Indicator {
    Off,
    /// Text such as "Phone's camera is on", from the name the person approved.
    On {
        text: String,
    },
}

/// Why a request to use the camera did not open a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AskError {
    /// Another phone has a session, or another prompt is open. Never replaced.
    #[error("the camera is in use or another request is waiting")]
    Busy,
    #[error("bad stream parameters: {0}")]
    Params(#[from] ParamError),
    #[error("request refused: {0}")]
    Request(RequestError),
}

/// What an answer to the camera prompt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecideResult {
    /// The answer was not for our prompt. Nothing changed.
    Stale,
    Allowed,
    Denied,
}

/// Why the stream did not start.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StartError {
    #[error("the camera was not allowed")]
    NotAllowed,
    #[error("the device was refused: {0}")]
    Device(#[from] DeviceError),
}

/// Why a frame was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("not streaming")]
    NotStreaming,
    /// From a device other than the one that owns the session. Ignored.
    #[error("the frame is not from the phone that owns the camera")]
    NotOwner,
    #[error("frame refused: {0}")]
    Refused(#[from] FrameRefused),
    /// The frame ended the session.
    #[error("the stream ended")]
    Ended(StopReason),
}

struct Owner {
    device_id: String,
    display_name: String,
    prompt: Option<PromptId>,
}

/// The camera session, the device it feeds, and the policy for that device.
pub struct CameraLink<C: VirtualCamera> {
    camera: C,
    policy: DevicePolicy,
    cfg: WatchdogConfig,
    state: CameraState,
    owner: Option<Owner>,
    queue: FrameQueue,
    dog: Option<Watchdog>,
}

impl<C: VirtualCamera> std::fmt::Debug for CameraLink<C> {
    /// No frame, no name: the state and counters only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraLink")
            .field("state", &self.state)
            .field("queue", &self.queue.counters())
            .finish_non_exhaustive()
    }
}

impl<C: VirtualCamera> CameraLink<C> {
    /// A session in [`CameraState::Idle`] that owns the camera it will write to.
    pub fn new(camera: C, policy: DevicePolicy, cfg: WatchdogConfig) -> Self {
        Self {
            camera,
            policy,
            cfg,
            state: CameraState::Idle,
            owner: None,
            queue: FrameQueue::new(QUEUE_FRAMES),
            dog: None,
        }
    }

    pub fn state(&self) -> CameraState {
        self.state
    }
    pub fn camera(&self) -> &C {
        &self.camera
    }
    pub fn queue(&self) -> &FrameQueue {
        &self.queue
    }
    pub fn watchdog(&self) -> Option<&Watchdog> {
        self.dog.as_ref()
    }

    fn is_active(&self) -> bool {
        matches!(
            self.state,
            CameraState::Asked | CameraState::Allowed | CameraState::Streaming
        )
    }

    /// The "camera is on" indicator. On while streaming, and also whenever the
    /// device itself is open, so a bug in the state cannot hide a live camera.
    pub fn indicator(&self) -> Indicator {
        if self.state != CameraState::Streaming && !self.camera.is_open() {
            return Indicator::Off;
        }
        let name = self.owner.as_ref().map_or("A device", |o| &o.display_name);
        Indicator::On {
            text: format!("{name}'s camera is on"),
        }
    }

    /// Whether the window must show the indicator now.
    pub fn is_camera_on(&self) -> bool {
        self.indicator() != Indicator::Off
    }

    /// A phone asks to be the camera (the `ability` request on signaling). On
    /// success the prompt is open (read it from `abilities.prompt()`); nothing
    /// is allowed and no frame accepted. The stream parameters come later, in
    /// the `camera` channel's start message, which opens only after the grant
    /// (`wire.rs`).
    pub fn ask(
        &mut self,
        abilities: &mut Abilities,
        device_id: &str,
        display_name: &str,
    ) -> Result<PromptId, AskError> {
        if self.is_active() {
            return Err(AskError::Busy);
        }
        // Every camera session needs its own Allow: drop a leftover grant.
        abilities.stop(device_id, Ability::Camera);
        let id = match abilities.request(device_id, display_name, Ability::Camera, Scope::Session) {
            Ok(p) => p.id(),
            Err(RequestError::Busy) => return Err(AskError::Busy),
            Err(e) => return Err(AskError::Request(e)),
        };
        self.owner = Some(Owner {
            device_id: device_id.to_string(),
            display_name: display_name.to_string(),
            prompt: Some(id),
        });
        self.queue = FrameQueue::new(QUEUE_FRAMES);
        self.dog = None;
        self.state = CameraState::Asked;
        Ok(id)
    }

    /// The person's answer. Only an answer to our own prompt does anything.
    pub fn decide(&mut self, abilities: &mut Abilities, id: PromptId, allow: bool) -> DecideResult {
        let ours = self.owner.as_ref().and_then(|o| o.prompt);
        if self.state != CameraState::Asked || ours != Some(id) {
            return DecideResult::Stale;
        }
        match abilities.decide(id, allow) {
            Outcome::Stale => DecideResult::Stale,
            Outcome::Denied { .. } => {
                self.finish(abilities, StopReason::Denied);
                DecideResult::Denied
            }
            Outcome::Granted(g) => {
                if g.ability != Ability::Camera {
                    // Not possible for our prompt; never trust it as ours.
                    abilities.stop(&g.device_id, g.ability);
                    self.finish(abilities, StopReason::Denied);
                    return DecideResult::Denied;
                }
                if let Some(o) = self.owner.as_mut() {
                    o.prompt = None;
                }
                self.state = CameraState::Allowed;
                DecideResult::Allowed
            }
        }
    }

    /// `device_id` sent the start message with `params` (already checked by
    /// [`StreamParams::new`]): open the device and start accepting frames.
    /// Needs state `Allowed`, `device_id` the phone that was allowed, the
    /// grant still held, and a device the policy allows. Another phone's start
    /// changes nothing. If the device is refused the session ends and the
    /// grant is revoked.
    pub fn start(
        &mut self,
        abilities: &mut Abilities,
        device_id: &str,
        params: StreamParams,
        now: Millis,
    ) -> Result<(), StartError> {
        let id = match (&self.owner, self.state) {
            (Some(o), CameraState::Allowed) if o.device_id == device_id => o.device_id.clone(),
            _ => return Err(StartError::NotAllowed),
        };
        if !abilities.is_granted(&id, Ability::Camera) {
            self.finish(abilities, StopReason::Revoked);
            return Err(StartError::NotAllowed);
        }
        let opened = self
            .policy
            .check(&self.camera)
            .and_then(|()| self.camera.open(&params));
        if let Err(e) = opened {
            self.finish(abilities, StopReason::DeviceFailed);
            return Err(e.into());
        }
        self.dog = Some(Watchdog::new(self.cfg, &params, now));
        self.state = CameraState::Streaming;
        Ok(())
    }

    /// A frame from `device_id`. Accepted only while Streaming, from the owner,
    /// with the grant held. The caller then calls [`pump`](Self::pump).
    pub fn on_frame(
        &mut self,
        abilities: &mut Abilities,
        device_id: &str,
        frame: Frame,
        now: Millis,
    ) -> Result<(), FrameError> {
        let Some(owner) = self.owner.as_ref().filter(|_| self.is_active()) else {
            return Err(FrameError::NotStreaming);
        };
        if owner.device_id != device_id {
            return Err(FrameError::NotOwner);
        }
        if self.state != CameraState::Streaming {
            return Err(FrameError::NotStreaming);
        }
        if !abilities.is_granted(device_id, Ability::Camera) {
            self.finish(abilities, StopReason::Revoked);
            return Err(FrameError::Ended(StopReason::Revoked));
        }
        let Some(dog) = self.dog.as_mut() else {
            return Err(FrameError::NotStreaming);
        };
        if let Err(refused) = dog.admit(frame.len(), now) {
            if dog.is_misbehaving() {
                self.finish(abilities, StopReason::Misbehaving);
                return Err(FrameError::Ended(StopReason::Misbehaving));
            }
            return Err(refused.into());
        }
        self.queue.push(frame);
        Ok(())
    }

    /// Write queued frames to the device. Returns how many. A failed write ends
    /// the session.
    pub fn pump(&mut self, abilities: &mut Abilities) -> usize {
        if self.state != CameraState::Streaming || self.revoked_elsewhere(abilities) {
            return 0;
        }
        let mut written = 0;
        while let Some(frame) = self.queue.pop() {
            if self.camera.write(frame.bytes()).is_err() {
                self.finish(abilities, StopReason::DeviceFailed);
                break;
            }
            written += 1;
        }
        written
    }

    /// Ends a streaming session whose grant is gone (revoked or stopped
    /// elsewhere), so the device never stays open on a dead grant.
    fn revoked_elsewhere(&mut self, abilities: &mut Abilities) -> bool {
        let granted = self
            .owner
            .as_ref()
            .is_some_and(|o| abilities.is_granted(&o.device_id, Ability::Camera));
        if self.state == CameraState::Streaming && !granted {
            self.finish(abilities, StopReason::Revoked);
            return true;
        }
        false
    }

    /// Call on a timer. Ends a stream whose grant is gone or that has gone
    /// quiet. Returns whether it did.
    pub fn tick(&mut self, abilities: &mut Abilities, now: Millis) -> bool {
        if self.revoked_elsewhere(abilities) {
            return true;
        }
        if self.state == CameraState::Streaming
            && self.dog.as_ref().is_some_and(|d| d.is_stalled(now))
        {
            self.finish(abilities, StopReason::Stalled);
            return true;
        }
        false
    }

    /// Stop, pressed on either device. Only the owner's stop does anything;
    /// another phone cannot end someone's session. Returns whether it ended one.
    pub fn stop(&mut self, abilities: &mut Abilities, device_id: &str) -> bool {
        self.end_for(abilities, device_id, StopReason::Stopped)
    }

    /// The session with `device_id` ended or the device was forgotten. Only
    /// the owner's matters; anyone else's leaves our state alone.
    pub fn end_session(&mut self, abilities: &mut Abilities, device_id: &str) -> bool {
        self.end_for(abilities, device_id, StopReason::SessionEnded)
    }

    fn end_for(&mut self, abilities: &mut Abilities, device_id: &str, why: StopReason) -> bool {
        let mine = self.is_active()
            && self
                .owner
                .as_ref()
                .is_some_and(|o| o.device_id == device_id);
        if mine {
            self.finish(abilities, why);
        }
        mine
    }

    /// The one way out: close the device, revoke the grant, remove our prompt,
    /// drop queued frames, and keep the reason.
    fn finish(&mut self, abilities: &mut Abilities, why: StopReason) {
        self.camera.close();
        if let Some(o) = self.owner.take() {
            abilities.stop(&o.device_id, Ability::Camera);
            if o.prompt.is_some() {
                abilities.withdraw(&o.device_id);
            }
        }
        self.queue.clear();
        self.dog = None;
        self.state = CameraState::Stopped(why);
    }
}

#[cfg(test)]
mod tests {
    use super::super::device::{DevicePath, FakeCamera};
    use super::*;
    use openplay_crypto::pairing::PairedStore;

    const A: &str = "phone-a";
    const B: &str = "phone-b";

    fn path() -> DevicePath {
        DevicePath::parse("/dev/video2").unwrap()
    }
    fn params() -> StreamParams {
        StreamParams::new("h264", 1280, 720, 30, 4000).unwrap()
    }
    fn abilities() -> Abilities {
        Abilities::new(PairedStore::new(std::path::PathBuf::from(
            "/nonexistent/openplay-camera-test.json",
        )))
    }
    fn link() -> CameraLink<FakeCamera> {
        CameraLink::new(
            FakeCamera::new(path(), true),
            DevicePolicy::chosen(path()),
            WatchdogConfig::default(),
        )
    }
    fn frame() -> Frame {
        Frame::new(vec![0, 0, 0, 1, 0x65])
    }
    /// Ask, allow and start for `A`.
    fn streaming() -> (CameraLink<FakeCamera>, Abilities) {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        assert_eq!(l.decide(&mut ab, id, true), DecideResult::Allowed);
        l.start(&mut ab, A, params(), Millis(0)).unwrap();
        (l, ab)
    }

    #[test]
    fn no_frame_before_allow() {
        let mut ab = abilities();
        let mut l = link();
        assert_eq!(
            l.on_frame(&mut ab, A, frame(), Millis(0)),
            Err(FrameError::NotStreaming)
        );
        l.ask(&mut ab, A, "Phone A").unwrap();
        assert_eq!(l.state(), CameraState::Asked);
        assert_eq!(
            l.on_frame(&mut ab, A, frame(), Millis(1)),
            Err(FrameError::NotStreaming)
        );
        assert_eq!(
            l.start(&mut ab, A, params(), Millis(1)),
            Err(StartError::NotAllowed)
        );
        assert!(!l.camera().is_open());
        assert!(!ab.is_granted(A, Ability::Camera));
    }

    #[test]
    fn allowed_but_not_started_accepts_no_frame() {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        l.decide(&mut ab, id, true);
        assert_eq!(l.state(), CameraState::Allowed);
        assert_eq!(
            l.on_frame(&mut ab, A, frame(), Millis(0)),
            Err(FrameError::NotStreaming)
        );
        assert!(!l.is_camera_on());
    }

    #[test]
    fn full_path_writes_frames_and_shows_the_indicator() {
        let (mut l, mut ab) = streaming();
        assert_eq!(l.state(), CameraState::Streaming);
        assert!(l.is_camera_on());
        assert_eq!(
            l.indicator(),
            Indicator::On {
                text: "Phone A's camera is on".into()
            }
        );
        l.on_frame(&mut ab, A, frame(), Millis(10)).unwrap();
        l.on_frame(&mut ab, A, frame(), Millis(20)).unwrap();
        assert_eq!(l.pump(&mut ab), 2);
        assert_eq!(l.camera().frames_written, 2);
    }

    #[test]
    fn indicator_is_on_exactly_while_the_device_is_open() {
        let mut ab = abilities();
        let mut l = link();
        assert_eq!(l.indicator(), Indicator::Off);
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        assert!(!l.is_camera_on());
        l.decide(&mut ab, id, true);
        assert!(!l.is_camera_on());
        l.start(&mut ab, A, params(), Millis(0)).unwrap();
        assert!(l.is_camera_on() && l.camera().is_open());
        l.stop(&mut ab, A);
        assert!(!l.is_camera_on() && !l.camera().is_open());
    }

    #[test]
    fn indicator_shows_even_if_the_state_says_stopped_but_the_device_is_open() {
        let mut l = link();
        l.camera.open(&params()).unwrap();
        assert!(l.is_camera_on());
    }

    #[test]
    fn deny_ends_it_with_no_grant() {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        assert_eq!(l.decide(&mut ab, id, false), DecideResult::Denied);
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Denied));
        assert!(!ab.is_granted(A, Ability::Camera));
        assert!(ab.prompt().is_none());
    }

    #[test]
    fn a_stale_answer_changes_nothing() {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        l.decide(&mut ab, id, true);
        // Answering the same prompt again is stale.
        assert_eq!(l.decide(&mut ab, id, false), DecideResult::Stale);
        assert_eq!(l.state(), CameraState::Allowed);
        assert!(ab.is_granted(A, Ability::Camera));
    }

    #[test]
    fn there_is_no_timeout_that_accepts() {
        let mut ab = abilities();
        let mut l = link();
        l.ask(&mut ab, A, "Phone A").unwrap();
        assert!(!l.tick(&mut ab, Millis(u64::MAX)));
        assert_eq!(l.state(), CameraState::Asked);
        assert!(!ab.is_granted(A, Ability::Camera));
    }

    #[test]
    fn a_second_phone_gets_busy_and_the_first_is_untouched() {
        let (mut l, mut ab) = streaming();
        assert_eq!(l.ask(&mut ab, B, "Phone B"), Err(AskError::Busy));
        assert_eq!(
            l.on_frame(&mut ab, B, frame(), Millis(5)),
            Err(FrameError::NotOwner)
        );
        assert!(!l.stop(&mut ab, B));
        assert!(!l.end_session(&mut ab, B));
        assert_eq!(l.state(), CameraState::Streaming);
        assert!(ab.is_granted(A, Ability::Camera));
        assert!(l.camera().is_open());
    }

    #[test]
    fn busy_while_asked_and_the_open_prompt_is_not_replaced() {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        assert_eq!(l.ask(&mut ab, B, "Phone B"), Err(AskError::Busy));
        assert_eq!(ab.prompt().unwrap().id(), id);
        assert_eq!(ab.prompt().unwrap().device_id(), A);
        // B's session ending does not clear A's prompt.
        l.end_session(&mut ab, B);
        assert_eq!(l.state(), CameraState::Asked);
        assert_eq!(ab.prompt().unwrap().id(), id);
    }

    #[test]
    fn another_prompt_open_gives_busy_and_leaves_us_idle() {
        let mut ab = abilities();
        ab.request("dev-x", "Other", Ability::Clipboard, Scope::Session)
            .unwrap();
        let mut l = link();
        assert_eq!(l.ask(&mut ab, A, "Phone A"), Err(AskError::Busy));
        assert_eq!(l.state(), CameraState::Idle);
        assert_eq!(ab.prompt().unwrap().device_id(), "dev-x");
    }

    #[test]
    fn a_bad_name_never_opens_a_prompt() {
        // Parameters are not asked for here; they come with start.
        let mut ab = abilities();
        let mut l = link();
        let e = l.ask(&mut ab, A, "Bad\u{202e}Name").unwrap_err();
        assert!(matches!(e, AskError::Request(RequestError::Invalid(_))));
        assert!(ab.prompt().is_none());
        assert_eq!(l.state(), CameraState::Idle);
    }

    #[test]
    fn a_leftover_grant_does_not_skip_the_allow() {
        let mut ab = abilities();
        let id = ab
            .request(A, "Phone A", Ability::Camera, Scope::Session)
            .unwrap()
            .id();
        ab.decide(id, true);
        let mut l = link();
        l.ask(&mut ab, A, "Phone A").unwrap();
        assert!(!ab.is_granted(A, Ability::Camera));
        assert_eq!(l.state(), CameraState::Asked);
    }

    #[test]
    fn stop_revokes_closes_and_allows_a_fresh_ask() {
        let (mut l, mut ab) = streaming();
        assert!(l.stop(&mut ab, A));
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Stopped));
        assert!(!ab.is_granted(A, Ability::Camera));
        assert_eq!(l.camera().closes, 1);
        assert_eq!(
            l.on_frame(&mut ab, A, frame(), Millis(1)),
            Err(FrameError::NotStreaming)
        );
        // B may now ask, and needs its own Allow.
        l.ask(&mut ab, B, "Phone B").unwrap();
        assert_eq!(l.state(), CameraState::Asked);
    }

    #[test]
    fn owner_leaving_while_asked_removes_the_prompt() {
        let mut ab = abilities();
        let mut l = link();
        l.ask(&mut ab, A, "Phone A").unwrap();
        assert!(l.end_session(&mut ab, A));
        assert!(ab.prompt().is_none());
        assert_eq!(l.state(), CameraState::Stopped(StopReason::SessionEnded));
    }

    #[test]
    fn a_grant_revoked_underneath_ends_the_stream() {
        let (mut l, mut ab) = streaming();
        ab.stop(A, Ability::Camera);
        assert_eq!(
            l.on_frame(&mut ab, A, frame(), Millis(1)),
            Err(FrameError::Ended(StopReason::Revoked))
        );
        assert!(!l.camera().is_open());
    }

    #[test]
    fn a_stalled_stream_ends() {
        let (mut l, mut ab) = streaming();
        l.on_frame(&mut ab, A, frame(), Millis(1_000)).unwrap();
        assert!(!l.tick(&mut ab, Millis(3_999)));
        assert!(l.tick(&mut ab, Millis(4_000)));
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Stalled));
        assert!(!l.is_camera_on());
        assert!(!ab.is_granted(A, Ability::Camera));
    }

    #[test]
    fn bad_frames_are_counted_and_a_run_of_them_ends_the_stream() {
        let (mut l, mut ab) = streaming();
        assert_eq!(
            l.on_frame(&mut ab, A, Frame::new(vec![]), Millis(1)),
            Err(FrameError::Refused(FrameRefused::Empty))
        );
        assert_eq!(l.watchdog().unwrap().refused_empty, 1);
        let mut last = Ok(());
        for _ in 0..40 {
            last = l.on_frame(&mut ab, A, Frame::new(vec![]), Millis(2));
        }
        assert_eq!(last, Err(FrameError::NotStreaming));
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Misbehaving));
    }

    #[test]
    fn a_full_queue_drops_the_oldest_and_counts() {
        let (mut l, mut ab) = streaming();
        for i in 0..(QUEUE_FRAMES as u64 + 3) {
            // Spread out so the rate limit is not the thing being tested.
            l.on_frame(&mut ab, A, frame(), Millis(i * 100)).unwrap();
        }
        assert_eq!(l.queue().len(), QUEUE_FRAMES);
        assert_eq!(l.queue().counters().dropped_oldest, 3);
    }

    #[test]
    fn a_failing_device_ends_the_stream() {
        let (mut l, mut ab) = streaming();
        l.camera.fail_writes();
        l.on_frame(&mut ab, A, frame(), Millis(1)).unwrap();
        assert_eq!(l.pump(&mut ab), 0);
        assert_eq!(l.state(), CameraState::Stopped(StopReason::DeviceFailed));
        assert!(!l.is_camera_on());
    }

    #[test]
    fn a_device_the_user_did_not_choose_is_never_opened() {
        for (cam, policy, want) in [
            (
                FakeCamera::new(path(), true),
                DevicePolicy::none(),
                DeviceError::NoneChosen,
            ),
            (
                FakeCamera::new(DevicePath::parse("/dev/video0").unwrap(), true),
                DevicePolicy::chosen(path()),
                DeviceError::NotChosen,
            ),
            (
                FakeCamera::new(path(), false),
                DevicePolicy::chosen(path()),
                DeviceError::NotLoopback,
            ),
        ] {
            let mut ab = abilities();
            let mut l = CameraLink::new(cam, policy, WatchdogConfig::default());
            let id = l.ask(&mut ab, A, "Phone A").unwrap();
            l.decide(&mut ab, id, true);
            assert_eq!(
                l.start(&mut ab, A, params(), Millis(0)),
                Err(StartError::Device(want))
            );
            assert_eq!(l.camera().opens, 0);
            assert!(!l.is_camera_on());
            assert!(!ab.is_granted(A, Ability::Camera));
            assert_eq!(l.state(), CameraState::Stopped(StopReason::DeviceFailed));
        }
    }

    #[test]
    fn debug_shows_no_frame_and_no_name() {
        let (mut l, mut ab) = streaming();
        l.on_frame(&mut ab, A, Frame::new(b"PIXELDATA".to_vec()), Millis(1))
            .unwrap();
        let s = format!("{l:?}");
        assert!(!s.contains("PIXEL") && !s.contains("Phone A") && !s.contains("phone-a"));
    }

    /// Only the phone that was allowed can start the camera.
    #[test]
    fn only_the_owner_can_start() {
        let mut ab = abilities();
        let mut l = link();
        let id = l.ask(&mut ab, A, "Phone A").unwrap();
        l.decide(&mut ab, id, true);
        assert_eq!(
            l.start(&mut ab, B, params(), Millis(0)),
            Err(StartError::NotAllowed)
        );
        assert_eq!(l.state(), CameraState::Allowed);
        assert!(!l.camera().is_open());
        l.start(&mut ab, A, params(), Millis(0)).unwrap();
        assert_eq!(l.state(), CameraState::Streaming);
    }

    /// A revoke made elsewhere: queued frames are not written and the device
    /// closes at the next pump or tick, not when the stall watchdog fires.
    #[test]
    fn pump_and_tick_end_a_revoked_stream_at_once() {
        let (mut l, mut ab) = streaming();
        l.on_frame(&mut ab, A, frame(), Millis(10)).unwrap();
        ab.stop(A, Ability::Camera);
        assert_eq!(l.pump(&mut ab), 0);
        assert_eq!(l.camera().frames_written, 0);
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Revoked));
        assert!(!l.camera().is_open());

        let (mut l, mut ab) = streaming();
        ab.stop(A, Ability::Camera);
        assert!(l.tick(&mut ab, Millis(1)));
        assert_eq!(l.state(), CameraState::Stopped(StopReason::Revoked));
        assert!(!l.camera().is_open());
    }
}
