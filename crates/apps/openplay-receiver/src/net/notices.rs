//! Notice Sync (#198), receiving side: "Show this device's notifications
//! here?", the `notices` data channel, and each cleaned notice shown as a
//! desktop notification with the phone's name: on Linux through the
//! desktop's `org.freedesktop.Notifications` service, on macOS through
//! `osascript`, on Windows as a toast (never run on Windows by a person).
//!
//! Two yeses are needed before anything is shown: Allow on the question, for
//! this cast only, and the device's "Show this phone's notices" switch, which
//! starts off every time. With the switch off a post is dropped; turning it
//! off takes down what it showed. The phone sends only apps its person
//! allowed there; with the switch on, this computer lets through each app the
//! phone sends (the switch is the computer's allow list for that phone, all
//! or nothing). Withdraw on the phone takes the notice down here. The end of
//! the channel, a Stop on either side or the end of the session takes down
//! every notice of that phone.
//!
//! **macOS cannot take a notice down or replace one** (the system gives no
//! handle): there a withdraw, the switch going off and the end of the cast
//! stop new notices only, and what was shown stays in Notification Centre
//! till the person clears it.
//!
//! No notice text, id or app name is logged.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use openplay_abilities::notice_sync::{
    Notice, NoticeMessage, NoticeReader, NoticeSink, NoticeSync, SinkError, MAX_SHOWN_TRACKED,
    NOTICES_CHANNEL_LABEL,
};
use openplay_abilities::{Ability, Outcome, PromptId, RequestError, Scope};
use openplay_pipeline::OpenedChannel;
use openplay_protocol::{AbilityAction, AbilityDenyReason};

use super::abilities::{
    answer, clear_ask, edit_view, grant_key, millis_since, NoticesPeer, PhoneAsk, SharedPhoneView,
};
use super::files::Frames;
use super::*;

/// One call to the desktop, made outside every lock.
#[derive(Clone, PartialEq, Eq)]
pub enum DesktopCall {
    Show {
        /// The phone's notice id, for replace and withdraw.
        id: String,
        app_name: String,
        summary: String,
        body: String,
    },
    Withdraw {
        id: String,
    },
}

impl std::fmt::Debug for DesktopCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Show { .. } => "Show { .. }",
            Self::Withdraw { .. } => "Withdraw { .. }",
        })
    }
}

/// Where notifications are shown.
#[derive(Clone)]
pub(super) enum Desktop {
    /// Nowhere: Notice Sync is refused as unsupported.
    // Made only where there is no backend.
    #[cfg_attr(
        any(target_os = "linux", target_os = "macos", target_os = "windows"),
        allow(dead_code)
    )]
    None,
    /// This system's notifications (`platform::DesktopNotifications`).
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    System,
    /// Records the calls, for tests and the `probe` feature. A shown notice
    /// gets the next number.
    #[cfg(any(test, feature = "probe"))]
    Fake(Arc<Mutex<Vec<DesktopCall>>>),
}

impl Desktop {
    fn system() -> Self {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        return Desktop::System;
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        Desktop::None
    }

    fn available(&self) -> bool {
        !matches!(self, Desktop::None)
    }

    /// Whether the texts are read as markup. Only the Linux service does;
    /// macOS and Windows show every character as it is. The fake is given
    /// what Linux is given.
    fn reads_markup(&self) -> bool {
        match self {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            Desktop::System => cfg!(target_os = "linux"),
            _ => true,
        }
    }
}

/// The desktop's side of one channel: the ids it gave the notices shown.
struct Shown {
    desktop: Desktop,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    system: Option<openplay_abilities::platform::DesktopNotifications>,
    /// The phone's id and the desktop's, oldest first.
    ids: VecDeque<(String, u32)>,
    #[cfg(any(test, feature = "probe"))]
    next_fake: u32,
}

impl Shown {
    fn new(desktop: Desktop) -> Self {
        Self {
            desktop,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            system: None,
            ids: VecDeque::new(),
            #[cfg(any(test, feature = "probe"))]
            next_fake: 0,
        }
    }

    fn take_id(&mut self, id: &str) -> Option<u32> {
        let at = self.ids.iter().position(|(i, _)| i == id)?;
        self.ids.remove(at).map(|(_, d)| d)
    }

    /// Plays `calls` on the desktop. A failure is counted, never logged with
    /// any text.
    async fn play(&mut self, calls: Vec<DesktopCall>) {
        for call in calls {
            match call {
                DesktopCall::Show {
                    id,
                    app_name,
                    summary,
                    body,
                } => {
                    let replaces = self.take_id(&id).unwrap_or(0);
                    if let Some(desktop_id) = self.show(replaces, &app_name, &summary, &body).await
                    {
                        if self.ids.len() >= MAX_SHOWN_TRACKED {
                            // The engine forgets it too; take it down now
                            // rather than leave one that cannot be withdrawn.
                            if let Some((_, old)) = self.ids.pop_front() {
                                self.close(old).await;
                            }
                        }
                        self.ids.push_back((id, desktop_id));
                    }
                }
                DesktopCall::Withdraw { id } => {
                    if let Some(desktop_id) = self.take_id(&id) {
                        self.close(desktop_id).await;
                    }
                }
            }
        }
    }

    /// Takes down everything this channel showed.
    async fn close_all(&mut self) {
        for (_, desktop_id) in std::mem::take(&mut self.ids) {
            self.close(desktop_id).await;
        }
    }

    async fn show(&mut self, replaces: u32, app: &str, summary: &str, body: &str) -> Option<u32> {
        match &self.desktop {
            Desktop::None => {
                let _ = (replaces, app, summary, body);
                None
            }
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            Desktop::System => {
                if self.system.is_none() {
                    self.system = openplay_abilities::platform::DesktopNotifications::connect()
                        .await
                        .ok();
                }
                let shown = self
                    .system
                    .as_ref()?
                    .show(app, replaces, summary, body)
                    .await;
                if shown.is_err() {
                    debug!("The desktop did not show a notice");
                }
                shown.ok()
            }
            #[cfg(any(test, feature = "probe"))]
            Desktop::Fake(calls) => {
                let _ = replaces;
                calls.lock().ok()?.push(DesktopCall::Show {
                    id: String::new(),
                    app_name: app.to_string(),
                    summary: summary.to_string(),
                    body: body.to_string(),
                });
                self.next_fake += 1;
                Some(self.next_fake)
            }
        }
    }

    async fn close(&mut self, desktop_id: u32) {
        match &self.desktop {
            Desktop::None => {
                let _ = desktop_id;
            }
            // On macOS this does nothing: a shown notice has no handle.
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            Desktop::System => {
                if let Some(system) = &self.system {
                    let _ = system.close(desktop_id).await;
                }
            }
            #[cfg(any(test, feature = "probe"))]
            Desktop::Fake(calls) => {
                if let Ok(mut calls) = calls.lock() {
                    calls.push(DesktopCall::Withdraw {
                        id: desktop_id.to_string(),
                    });
                }
            }
        }
    }
}

/// The phone writes these texts, and a desktop may read markup in them
/// (links, images): `&`, `<` and `>` are escaped so all of it shows as text.
/// Only for a desktop that reads markup ([`Desktop::reads_markup`]).
fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// The engine's sink: it only collects what to do, so the engine can run
/// under the grants' lock and the desktop is called after.
struct Collect {
    phone: String,
    /// Whether the desktop reads markup, so the texts must be escaped.
    markup: bool,
    calls: std::cell::RefCell<Vec<DesktopCall>>,
}

impl NoticeSink for Collect {
    fn show(&self, notice: &Notice) -> Result<(), SinkError> {
        let summary = format!("{}: {}", notice.app_label(), notice.title());
        let (summary, body) = if self.markup {
            (escape_markup(&summary), escape_markup(notice.body()))
        } else {
            (summary, notice.body().to_string())
        };
        self.calls.borrow_mut().push(DesktopCall::Show {
            id: notice.id().to_string(),
            app_name: format!("{} (OpenPlay)", self.phone),
            summary,
            body,
        });
        Ok(())
    }
    fn withdraw(&self, id: &str) -> Result<(), SinkError> {
        self.calls
            .borrow_mut()
            .push(DesktopCall::Withdraw { id: id.to_string() });
        Ok(())
    }
}

/// What the session loop tells a running `notices` channel.
#[derive(Debug, Clone, Copy)]
pub(super) enum NoticeCommand {
    /// The switch was turned off: take down what is shown.
    Hide,
}

#[derive(Default)]
struct Link {
    /// The accept rule's flag.
    allowed: Arc<AtomicBool>,
    /// "Show this phone's notices". Off at the start of every cast.
    show: Arc<AtomicBool>,
    prompt: Option<PromptId>,
    /// A no stands for the rest of the cast.
    denied: bool,
    /// Dropping it ends the channel's task, which takes down every notice
    /// and closes the channel.
    task: Option<mpsc::UnboundedSender<NoticeCommand>>,
}

/// Everything the session loop holds for Notice Sync.
pub(super) struct NoticesHub {
    links: HashMap<ConnectionId, Link>,
    rules: Arc<files::Rules>,
    view: SharedPhoneView,
    pub(super) desktop: Desktop,
    started: Instant,
}

impl NoticesHub {
    pub(super) fn new(rules: Arc<files::Rules>, view: SharedPhoneView) -> Self {
        Self {
            links: HashMap::new(),
            rules,
            view,
            desktop: Desktop::system(),
            started: Instant::now(),
        }
    }

    pub(super) fn flag(&mut self, connection: ConnectionId) -> Arc<AtomicBool> {
        Arc::clone(&self.links.entry(connection).or_default().allowed)
    }

    /// A `notices` ability message from an approved session.
    pub(super) fn on_ability(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        action: AbilityAction,
        via_internet: bool,
        room_mode: bool,
    ) {
        let deny = |reason| answer(reply, NOTICES_CHANNEL_LABEL, AbilityAction::Deny { reason });
        match action {
            AbilityAction::Request => {
                // A shared board would show one guest's messages to the room.
                if room_mode || !self.desktop.available() {
                    deny(AbilityDenyReason::Unsupported);
                    return;
                }
                if self.links.get(&connection).is_some_and(|l| l.denied) {
                    deny(AbilityDenyReason::Denied);
                    return;
                }
                let Ok(mut abilities) = self.rules.abilities.lock() else {
                    deny(AbilityDenyReason::Other);
                    return;
                };
                let asked = abilities
                    .request(
                        &grant_key(connection),
                        name,
                        Ability::Notices,
                        Scope::Session,
                    )
                    .map(|p| p.id());
                drop(abilities);
                match asked {
                    Ok(prompt) => {
                        info!(%connection, "Sender asks to show its notices; asking the user");
                        self.links.entry(connection).or_default().prompt = Some(prompt);
                        edit_view(&self.view, |view| {
                            view.ask = Some(PhoneAsk {
                                connection,
                                sender_name: name.to_string(),
                                prompt,
                                ability: Ability::Notices,
                                device: None,
                                via_internet,
                            });
                        });
                    }
                    Err(RequestError::AlreadyGranted) => {
                        answer(reply, NOTICES_CHANNEL_LABEL, AbilityAction::Grant)
                    }
                    Err(RequestError::Busy) => {
                        let own = self
                            .links
                            .get(&connection)
                            .is_some_and(|l| l.prompt.is_some());
                        if !own {
                            deny(AbilityDenyReason::Busy);
                        }
                    }
                    Err(_) => deny(AbilityDenyReason::Other),
                }
            }
            AbilityAction::Stop => {
                info!(%connection, "Sender stopped Notice Sync");
                self.stop(connection);
            }
            AbilityAction::Grant | AbilityAction::Deny { .. } | AbilityAction::Unknown => {}
        }
    }

    /// The person answered "Show this device's notifications here?".
    pub(super) fn decide(
        &mut self,
        connection: ConnectionId,
        reply: &ConnectionHandle,
        name: &str,
        prompt: PromptId,
        allow: bool,
    ) {
        let Some(link) = self
            .links
            .get_mut(&connection)
            .filter(|l| l.prompt == Some(prompt))
        else {
            return;
        };
        link.prompt = None;
        clear_ask(&self.view, connection, Ability::Notices);
        let outcome = match self.rules.abilities.lock() {
            Ok(mut abilities) => abilities.decide(prompt, allow),
            Err(_) => Outcome::Stale,
        };
        match outcome {
            Outcome::Granted(_) => {
                info!(%connection, "User allowed Notice Sync (the switch is still off)");
                link.allowed.store(true, Ordering::SeqCst);
                link.show.store(false, Ordering::SeqCst);
                let name = name.to_string();
                edit_view(&self.view, |view| {
                    view.notices.retain(|p| p.connection != connection);
                    view.notices.push(NoticesPeer {
                        connection,
                        sender_name: name,
                        show: false,
                        connected: false,
                    });
                });
                answer(reply, NOTICES_CHANNEL_LABEL, AbilityAction::Grant);
            }
            Outcome::Denied { .. } => {
                link.denied = true;
                answer(
                    reply,
                    NOTICES_CHANNEL_LABEL,
                    AbilityAction::Deny {
                        reason: AbilityDenyReason::Denied,
                    },
                );
            }
            Outcome::Stale => answer(
                reply,
                NOTICES_CHANNEL_LABEL,
                AbilityAction::Deny {
                    reason: AbilityDenyReason::Other,
                },
            ),
        }
    }

    /// The "Show this phone's notices" switch.
    pub(super) fn set_show(&mut self, connection: ConnectionId, show: bool) {
        let Some(link) = self.links.get(&connection) else {
            return;
        };
        if !link.allowed.load(Ordering::SeqCst) {
            return;
        }
        link.show.store(show, Ordering::SeqCst);
        if !show {
            if let Some(task) = &link.task {
                let _ = task.send(NoticeCommand::Hide);
            }
        }
        edit_view(&self.view, |view| {
            for peer in view
                .notices
                .iter_mut()
                .filter(|p| p.connection == connection)
            {
                peer.show = show;
            }
        });
    }

    /// The grant goes, the channel closes, every notice comes down.
    fn stop(&mut self, connection: ConnectionId) {
        if let Some(link) = self.links.get_mut(&connection) {
            link.allowed.store(false, Ordering::SeqCst);
            link.show.store(false, Ordering::SeqCst);
            link.prompt = None;
            link.task = None;
        }
        if let Ok(mut abilities) = self.rules.abilities.lock() {
            let key = grant_key(connection);
            abilities.stop(&key, Ability::Notices);
            if abilities
                .prompt()
                .is_some_and(|p| p.device_id() == key && p.ability() == Ability::Notices)
            {
                abilities.withdraw(&key);
            }
        }
        clear_ask(&self.view, connection, Ability::Notices);
        edit_view(&self.view, |view| {
            view.notices.retain(|p| p.connection != connection);
        });
    }

    /// Stop pressed here: the device is told, and not asked about again this
    /// cast.
    pub(super) fn stop_here(&mut self, connection: ConnectionId, reply: Option<&ConnectionHandle>) {
        info!(%connection, "User stopped Notice Sync");
        self.stop(connection);
        if let Some(link) = self.links.get_mut(&connection) {
            link.denied = true;
        }
        if let Some(reply) = reply {
            answer(reply, NOTICES_CHANNEL_LABEL, AbilityAction::Stop);
        }
    }

    /// A data channel labelled `notices`, let through by the accept rule.
    pub(super) fn on_channel(
        &mut self,
        connection: ConnectionId,
        name: &str,
        reply: &ConnectionHandle,
        opened: OpenedChannel,
    ) {
        let (channel, events) = opened;
        let key = grant_key(connection);
        let granted = self
            .rules
            .abilities
            .lock()
            .is_ok_and(|a| a.is_granted(&key, Ability::Notices));
        let link = self.links.entry(connection).or_default();
        if !granted
            || !link.allowed.load(Ordering::SeqCst)
            || link.task.as_ref().is_some_and(|t| !t.is_closed())
        {
            channel.close();
            return;
        }
        let (commands_tx, commands) = mpsc::unbounded_channel();
        link.task = Some(commands_tx);
        edit_view(&self.view, |view| {
            for peer in view
                .notices
                .iter_mut()
                .filter(|p| p.connection == connection)
            {
                peer.connected = true;
            }
        });
        let task = NoticeTask {
            connection,
            phone: name.to_string(),
            rules: Arc::clone(&self.rules),
            view: Arc::clone(&self.view),
            allowed: Arc::clone(&link.allowed),
            show: Arc::clone(&link.show),
            desktop: self.desktop.clone(),
            started: self.started,
            tell: Some(reply.clone()),
        };
        let closer = channel.clone();
        tokio::spawn(task.run(events, commands, move || closer.close()));
    }

    /// The session of `connection` is over.
    pub(super) fn end(&mut self, connection: ConnectionId) {
        self.stop(connection);
        self.links.remove(&connection);
    }
}

/// How a `notices` channel came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    StoppedHere,
    ClosedByPeer,
    BrokeTheRules,
}

/// One `notices` channel, from when it opens until it closes.
pub(super) struct NoticeTask {
    pub(super) connection: ConnectionId,
    pub(super) phone: String,
    pub(super) rules: Arc<files::Rules>,
    pub(super) view: SharedPhoneView,
    pub(super) allowed: Arc<AtomicBool>,
    pub(super) show: Arc<AtomicBool>,
    pub(super) desktop: Desktop,
    pub(super) started: Instant,
    /// Where to tell the device that sharing stopped. `None` in tests.
    pub(super) tell: Option<ConnectionHandle>,
}

impl NoticeTask {
    pub(super) async fn run<F: Frames>(
        self,
        mut frames: F,
        mut commands: mpsc::UnboundedReceiver<NoticeCommand>,
        close: impl Fn(),
    ) {
        let key = grant_key(self.connection);
        let mut sync = NoticeSync::new(&key);
        let mut reader = NoticeReader::new(millis_since(self.started));
        let mut shown = Shown::new(self.desktop.clone());
        let ended = loop {
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(NoticeCommand::Hide) => shown.close_all().await,
                    None => break Ended::StoppedHere,
                },
                frame = frames.next() => {
                    let Some(frame) = frame else { break Ended::ClosedByPeer };
                    let now = millis_since(self.started);
                    let Ok(message) = reader.read(&frame, now) else {
                        break Ended::BrokeTheRules;
                    };
                    let collect = Collect {
                        phone: self.phone.clone(),
                        markup: self.desktop.reads_markup(),
                        calls: Default::default(),
                    };
                    {
                        let Ok(abilities) = self.rules.abilities.lock() else {
                            break Ended::BrokeTheRules;
                        };
                        let showing = self.show.load(Ordering::SeqCst)
                            && self.allowed.load(Ordering::SeqCst);
                        match message {
                            // The switch is off: dropped, not queued.
                            NoticeMessage::Post(_) if !showing => {}
                            NoticeMessage::Post(raw) => {
                                // The switch is this computer's allow list
                                // for this phone: every app the phone sends.
                                let _ = sync.allow_app(&raw.app_id);
                                let _ = sync.handle(&abilities, NoticeMessage::Post(raw), now);
                            }
                            withdraw @ NoticeMessage::Withdraw { .. } => {
                                let _ = sync.handle(&abilities, withdraw, now);
                            }
                        }
                        sync.flush(&abilities, &collect, now);
                    }
                    shown.play(collect.calls.into_inner()).await;
                }
            }
        };
        if ended != Ended::ClosedByPeer {
            close();
        }
        // Every notice of this phone comes down with its channel.
        shown.close_all().await;
        if ended != Ended::StoppedHere {
            // The permission ends with the channel, as for the clipboard.
            self.allowed.store(false, Ordering::SeqCst);
            self.show.store(false, Ordering::SeqCst);
            if let Ok(mut abilities) = self.rules.abilities.lock() {
                abilities.stop(&key, Ability::Notices);
            }
            if let Some(reply) = &self.tell {
                answer(reply, NOTICES_CHANNEL_LABEL, AbilityAction::Stop);
            }
            if ended == Ended::BrokeTheRules {
                info!("The sender broke the notices rules; closing the channel");
            }
            let connection = self.connection;
            edit_view(&self.view, |view| {
                view.notices.retain(|p| p.connection != connection);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplay_abilities::notice_sync::{sanitize, RawNotice};

    /// Privacy review: a phone cannot put a link or an image on the desktop.
    #[test]
    fn markup_from_the_phone_is_shown_as_text() {
        let raw = RawNotice {
            id: "n1".into(),
            app_id: "com.example.chat".into(),
            app_label: "Chat <b>".into(),
            title: "Tom & Jerry".into(),
            body: "<a href=\"https://example.invalid\">open</a> <img src=\"x\">".into(),
            posted_at_ms: 1,
        };
        let shown = |markup| {
            let sink = Collect {
                phone: "Guest".into(),
                markup,
                calls: Default::default(),
            };
            sink.show(&sanitize(&raw).unwrap()).unwrap();
            match sink.calls.into_inner().remove(0) {
                DesktopCall::Show { summary, body, .. } => (summary, body),
                DesktopCall::Withdraw { .. } => panic!("a notice is shown"),
            }
        };
        let (summary, body) = shown(true);
        assert_eq!(summary, "Chat &lt;b&gt;: Tom &amp; Jerry");
        assert_eq!(
            body,
            "&lt;a href=\"https://example.invalid\"&gt;open&lt;/a&gt; &lt;img src=\"x\"&gt;"
        );
        // A desktop that reads no markup is given the text as it is, or it
        // would show "&amp;" on the screen.
        let (summary, body) = shown(false);
        assert_eq!(summary, "Chat <b>: Tom & Jerry");
        assert_eq!(body, raw.body);
    }

    /// Only Linux reads markup; the fake is given what Linux is given.
    #[test]
    fn only_a_desktop_that_reads_markup_is_escaped_for() {
        assert!(Desktop::Fake(Default::default()).reads_markup());
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        assert_eq!(Desktop::System.reads_markup(), cfg!(target_os = "linux"));
    }
}
