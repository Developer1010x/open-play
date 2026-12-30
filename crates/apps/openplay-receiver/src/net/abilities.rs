//! What the window shows for touch control (`input.rs`), Camera Link
//! (`camera.rs`), Notice Sync (`notices.rs`) and Pick Up (`link.rs`): the one
//! question of the four that may be on screen, the "being controlled" and
//! "camera is on" indicators, each phone's "Show this phone's notices"
//! switch, and a link that waits for Open.
//!
//! As for files and the clipboard, nothing here lets a device in. It reaches
//! these only over a session approved with Allow and the code, and then a
//! person must allow the ability itself, for this cast only. A grant never
//! outlives the session.

use openplay_abilities::{Ability, PromptId, LINK_CHANNEL_LABEL};
use openplay_protocol::{AbilityAction, AbilityMessage};

use super::*;

/// What the window shows about the phone abilities.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneView {
    /// "Let this device control this computer?" and the like.
    pub ask: Option<PhoneAsk>,
    /// Another device can type and click here now (or is about to).
    pub input: Option<InputShown>,
    /// A phone's camera feeds the virtual camera now.
    pub camera: Option<CameraShown>,
    /// Devices allowed to send their notices, with their switch.
    pub notices: Vec<NoticesPeer>,
    /// Devices links may be sent to and may come from (Pick Up).
    pub links: Vec<LinkPeer>,
    /// The link that waits for Open or Dismiss.
    pub link: Option<LinkShown>,
    /// The last thing worth telling the person, in one sentence.
    pub note: Option<String>,
    /// Written by the window, not the session: a question (any of them,
    /// a files offer included) is on screen. Touch control is paused while
    /// it is, so a controlling device cannot answer it.
    pub question_on_screen: bool,
}

/// One of the four questions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneAsk {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The answer must name this question.
    pub prompt: PromptId,
    pub ability: Ability,
    /// Camera Link: the virtual camera the picture would go to.
    pub device: Option<String>,
    /// The cast came through a relay.
    pub via_internet: bool,
}

impl PhoneAsk {
    /// The question, in the person's words.
    pub fn question(&self) -> &'static str {
        match self.ability {
            Ability::Input => "Let this device control this computer?",
            Ability::Camera => "Use this device's camera as this computer's webcam?",
            Ability::Notices => "Show this device's notifications here?",
            Ability::Link => "Send web links to and from this device?",
            _ => "Allow this device?",
        }
    }

    /// Camera Link: where the picture will appear, and who can see it.
    pub fn device_line(&self) -> Option<String> {
        self.device.as_ref().map(|device| {
            format!("It will appear as {device}; any app using that camera will see the phone.")
        })
    }
}

/// The "being controlled" indicator. It must be on screen for as long as
/// this is `Some`, with its Stop button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputShown {
    pub connection: ConnectionId,
    /// Names the device (its name is sanitised) and what it controls.
    pub text: String,
    pub paused: bool,
    pub hint: &'static str,
    /// The window has told the session it drew this. Until then nothing is
    /// played.
    pub drawn: bool,
}

/// The "camera is on" indicator, with its Stop button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraShown {
    pub connection: ConnectionId,
    pub text: String,
}

/// A device allowed to send notices this cast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticesPeer {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// "Show this phone's notices". Off until a person turns it on.
    pub show: bool,
    /// The `notices` channel is open.
    pub connected: bool,
}

/// A device allowed to use Pick Up this cast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPeer {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The `link` channel is open. Before that nothing can cross, but Stop
    /// must already be there.
    pub connected: bool,
    /// The cast came through a relay.
    pub via_internet: bool,
}

/// A checked link from a device, waiting for a person. `LinkOffer` prints
/// nothing of the link in `Debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkShown {
    pub connection: ConnectionId,
    pub sender_name: String,
    /// The cast came through a relay.
    pub via_internet: bool,
    pub offer: openplay_abilities::LinkOffer,
}

pub type SharedPhoneView = Arc<Mutex<PhoneView>>;

pub(super) fn edit_view(view: &SharedPhoneView, edit: impl FnOnce(&mut PhoneView)) {
    match view.lock() {
        Ok(mut guard) => edit(&mut guard),
        Err(e) => warn!("Phone view lock poisoned, dropping update: {e}"),
    }
}

/// Takes `ability`'s question off the screen if it is `connection`'s.
pub(super) fn clear_ask(view: &SharedPhoneView, connection: ConnectionId, ability: Ability) {
    edit_view(view, |view| {
        if view
            .ask
            .as_ref()
            .is_some_and(|a| a.connection == connection && a.ability == ability)
        {
            view.ask = None;
        }
    });
}

/// Takes the question off the screen if it is exactly this one (device,
/// ability and prompt). False if it is not: the answer is for an old
/// question and must change nothing.
pub(super) fn take_ask(
    view: &SharedPhoneView,
    connection: ConnectionId,
    ability: Ability,
    prompt: PromptId,
) -> bool {
    let mut taken = false;
    edit_view(view, |view| {
        if view.ask.as_ref().is_some_and(|a| {
            a.connection == connection && a.ability == ability && a.prompt == prompt
        }) {
            view.ask = None;
            taken = true;
        }
    });
    taken
}

/// Sends an ability answer of `kind` to the device.
pub(super) fn answer(reply: &ConnectionHandle, kind: &str, action: AbilityAction) {
    reply.send(SignalingMessage::Ability(AbilityMessage::new(kind, action)));
}

/// The name a connection's grants are kept under, as for files.
pub(super) fn grant_key(connection: ConnectionId) -> String {
    connection.to_string()
}

/// Milliseconds on a clock that starts with the hub.
pub(super) fn millis_since(started: std::time::Instant) -> openplay_abilities::input::Millis {
    openplay_abilities::input::Millis(started.elapsed().as_millis() as u64)
}

/// Runs a future that has nothing to wait for to its end, now. The engines
/// of `openplay-abilities` are `async` because a real injector may wait;
/// here every injector and sink only queues, so their futures are ready at
/// once and can run under the grants' lock. `None` if one did wait: the
/// caller then treats the call as not made, which only ever refuses.
pub(super) fn now_or_never<F: std::future::Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(out) => Some(out),
        std::task::Poll::Pending => None,
    }
}

/// Everything the session loop holds for these four abilities.
pub(super) struct PhoneHub {
    pub(super) input: input::InputHub,
    pub(super) camera: camera::CameraHub,
    pub(super) notices: notices::NoticesHub,
    pub(super) link: link::LinkHub,
    rules: Arc<files::Rules>,
}

impl PhoneHub {
    pub(super) fn new(rules: Arc<files::Rules>, view: SharedPhoneView) -> Self {
        Self {
            input: input::InputHub::new(Arc::clone(&rules), Arc::clone(&view)),
            camera: camera::CameraHub::new(Arc::clone(&rules), Arc::clone(&view)),
            notices: notices::NoticesHub::new(Arc::clone(&rules), Arc::clone(&view)),
            link: link::LinkHub::new(Arc::clone(&rules), view),
            rules,
        }
    }

    /// What the window would show now.
    #[cfg(test)]
    pub(super) fn view_now(&self) -> PhoneView {
        self.input
            .shared
            .view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// Starts over with the window's view. Only before the first session.
    pub(super) fn set_view(&mut self, view: SharedPhoneView) {
        *self = Self::new(Arc::clone(&self.rules), view);
    }
}

impl SessionLoop {
    /// An ability message for one of the four, from an approved session.
    /// True if it was one of them.
    pub(super) fn handle_phone_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        ability: &AbilityMessage,
    ) -> bool {
        let via_internet = self
            .active
            .iter()
            .any(|a| a.connection == connection && a.via_relay);
        let room = self.config.room_mode;
        let hub = &mut self.phone;
        match ability.kind.as_str() {
            openplay_abilities::input::INPUT_CHANNEL_LABEL => {
                hub.input.on_ability(
                    connection,
                    reply,
                    name,
                    ability.action.clone(),
                    room,
                    via_internet,
                );
            }
            openplay_abilities::camera_link::CAMERA_CHANNEL_LABEL => {
                hub.camera.on_ability(
                    connection,
                    reply,
                    name,
                    ability.action.clone(),
                    room,
                    via_internet,
                );
            }
            openplay_abilities::notice_sync::NOTICES_CHANNEL_LABEL => {
                hub.notices.on_ability(
                    connection,
                    reply,
                    name,
                    ability.action.clone(),
                    via_internet,
                    room,
                );
            }
            LINK_CHANNEL_LABEL => {
                hub.link.on_ability(
                    connection,
                    reply,
                    name,
                    ability.action.clone(),
                    room,
                    via_internet,
                );
            }
            _ => return false,
        }
        true
    }

    /// A person answered one of the four questions.
    pub(super) fn handle_phone_decision(
        &mut self,
        connection: ConnectionId,
        prompt: PromptId,
        ability: Ability,
        allow: bool,
    ) {
        let Some(active) = self.active.iter().find(|a| a.connection == connection) else {
            return;
        };
        let (reply, name) = (active.reply.clone(), active.display_name.clone());
        match ability {
            Ability::Input => self.phone.input.decide(connection, prompt, allow),
            Ability::Camera => self.phone.camera.decide(connection, &reply, prompt, allow),
            Ability::Notices => {
                self.phone
                    .notices
                    .decide(connection, &reply, &name, prompt, allow);
            }
            Ability::Link => {
                let via_internet = active.via_relay;
                self.phone
                    .link
                    .decide(connection, &reply, &name, prompt, allow, via_internet);
            }
            _ => {}
        }
    }

    /// Open or Dismiss was pressed on a link. A device whose links are
    /// dismissed again and again is stopped, as if Stop was pressed.
    pub(super) fn answer_link(
        &mut self,
        connection: ConnectionId,
        id: openplay_abilities::LinkPromptId,
        open: bool,
    ) {
        if self.phone.link.answer(connection, id, open) {
            self.stop_phone_ability(connection, Ability::Link);
            edit_view(&self.phone.link.view, |view| {
                view.note = Some("Pick Up is off: too many links were dismissed.".to_string());
            });
        }
    }

    /// Stop pressed here for one of the four. The cast carries on.
    pub(super) fn stop_phone_ability(&mut self, connection: ConnectionId, ability: Ability) {
        let reply = self
            .active
            .iter()
            .find(|a| a.connection == connection)
            .map(|a| a.reply.clone());
        match ability {
            Ability::Input => self.phone.input.take_back(connection),
            Ability::Camera => self.phone.camera.stop_here(connection),
            Ability::Notices => self.phone.notices.stop_here(connection, reply.as_ref()),
            Ability::Link => self.phone.link.stop_here(connection, reply.as_ref()),
            _ => {}
        }
    }

    /// A channel for one of the four. Given back if it is for something else.
    pub(super) fn handle_phone_channel(
        &mut self,
        connection: ConnectionId,
        opened: OpenedChannel,
    ) -> Result<(), OpenedChannel> {
        let label = opened.0.label().to_string();
        let found = self
            .active
            .iter()
            .find(|a| a.connection == connection)
            .map(|a| (a.display_name.clone(), a.reply.clone(), a.via_relay));
        let Some((name, reply, via_internet)) = found else {
            if [
                openplay_abilities::input::INPUT_CHANNEL_LABEL,
                openplay_abilities::camera_link::CAMERA_CHANNEL_LABEL,
                openplay_abilities::notice_sync::NOTICES_CHANNEL_LABEL,
                LINK_CHANNEL_LABEL,
            ]
            .contains(&label.as_str())
            {
                opened.0.close();
                return Ok(());
            }
            return Err(opened);
        };
        match label.as_str() {
            openplay_abilities::input::INPUT_CHANNEL_LABEL => {
                self.phone.input.on_channel(connection, opened);
            }
            openplay_abilities::camera_link::CAMERA_CHANNEL_LABEL => {
                self.phone.camera.on_channel(connection, opened);
            }
            openplay_abilities::notice_sync::NOTICES_CHANNEL_LABEL => {
                self.phone
                    .notices
                    .on_channel(connection, &name, &reply, opened);
            }
            LINK_CHANNEL_LABEL => {
                self.phone
                    .link
                    .on_channel(connection, &name, &reply, via_internet, opened);
            }
            _ => return Err(opened),
        }
        Ok(())
    }

    /// The accept rule's flags of `connection` for the four channels.
    pub(super) fn phone_flags(&mut self, connection: ConnectionId) -> PhoneFlags {
        PhoneFlags {
            input: self.phone.input.flag(connection),
            camera: self.phone.camera.flag(connection),
            notices: self.phone.notices.flag(connection),
            link: self.phone.link.flag(connection),
        }
    }

    /// The session of `connection` is over: every grant of the four goes.
    pub(super) fn end_phone(&mut self, connection: ConnectionId) {
        self.phone.input.end(connection);
        self.phone.camera.end(connection);
        self.phone.notices.end(connection);
        self.phone.link.end(connection);
    }

    /// Called on the liveness tick and after anything that may have changed
    /// the cast prompt: a cast question on screen pauses touch control.
    pub(super) fn sync_phone(&mut self) {
        let cast_prompt = matches!(
            self.status_now(),
            Status::PendingConsent { .. } | Status::ShowingCode { .. }
        );
        self.phone.input.sync(cast_prompt);
        self.phone.camera.tick();
    }

    fn status_now(&self) -> Status {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(Status::Waiting)
    }
}

/// What the accept rule of one connection reads for the four channels.
pub(super) struct PhoneFlags {
    pub(super) input: Arc<std::sync::atomic::AtomicBool>,
    pub(super) camera: Arc<std::sync::atomic::AtomicBool>,
    pub(super) notices: Arc<std::sync::atomic::AtomicBool>,
    pub(super) link: Arc<std::sync::atomic::AtomicBool>,
}

impl PhoneFlags {
    /// Whether a channel labelled `label` may open now.
    pub(super) fn allows(&self, label: &str) -> bool {
        use std::sync::atomic::Ordering;
        let flag = match label {
            openplay_abilities::input::INPUT_CHANNEL_LABEL => &self.input,
            openplay_abilities::camera_link::CAMERA_CHANNEL_LABEL => &self.camera,
            openplay_abilities::notice_sync::NOTICES_CHANNEL_LABEL => &self.notices,
            LINK_CHANNEL_LABEL => &self.link,
            _ => return false,
        };
        flag.load(Ordering::SeqCst)
    }
}
