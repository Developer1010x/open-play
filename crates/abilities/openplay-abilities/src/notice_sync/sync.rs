//! The state of Notice Sync for one session with one device: grant check,
//! allow list, rate limits, the bounded queue, replace and withdraw.

use std::collections::{HashMap, VecDeque};

use crate::input::Millis;
use crate::{Abilities, Ability};

use super::apps::{AllowError, AppAllowList};
use super::notice::{sanitize, Notice, NoticeError, RawNotice};
use super::rate::Window;
use super::sink::NoticeSink;

/// Notices waiting to be shown; past this the oldest is dropped.
pub const MAX_QUEUE: usize = 20;
/// Ids remembered as on screen, so a withdraw can reach the sink.
pub const MAX_SHOWN_TRACKED: usize = 64;
/// Length of both rate-limit windows.
pub const RATE_WINDOW_MS: u64 = 10_000;
/// Notices let through per window, from all apps together.
pub const GLOBAL_RATE_MAX: usize = 10;
/// Notices let through per window, from one app.
pub const PER_APP_RATE_MAX: usize = 5;

/// A message from the phone, as `wire.rs` reads it off the `notices` channel.
#[derive(Clone, PartialEq, Eq)]
pub enum NoticeMessage {
    /// Show this, or replace the notice with the same id.
    Post(RawNotice),
    /// The notice was dismissed on the phone: take it down here too.
    Withdraw { id: String },
}

// By hand: the id of a withdraw comes off the wire, so it is the other
// device's text. Lengths only, as for `RawNotice`.
impl std::fmt::Debug for NoticeMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Post(raw) => f.debug_tuple("Post").field(raw).finish(),
            Self::Withdraw { id } => write!(f, "Withdraw {{ id_len: {} }}", id.len()),
        }
    }
}

/// What a message that was not dropped did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accepted {
    /// Queued as new. `evicted` is true when the oldest was dropped for room.
    Queued { evicted: bool },
    /// Replaced the queued notice with the same id.
    Replaced,
    /// Removed a notice that was queued or shown.
    Withdrawn,
    /// Nothing with that id was queued or shown.
    NothingToWithdraw,
}

/// Why a notice was not queued. Each has a counter in [`Stats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// `Ability::Notices` is not granted to the device.
    NotGranted,
    Invalid(NoticeError),
    /// The app is not on the allow list.
    UnknownApp,
    RateLimited,
}

/// How many were dropped, by reason. Counts only; never text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub not_granted: u64,
    pub invalid: u64,
    pub unknown_app: u64,
    pub rate_limited: u64,
    /// Oldest queued notice dropped because the queue was full.
    pub queue_overflow: u64,
    /// The sink refused or failed to show it.
    pub sink_failed: u64,
}

/// What one [`NoticeSync::flush`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlushReport {
    pub shown: usize,
    pub failed: usize,
}

/// Notice Sync for one session with `device_id`.
pub struct NoticeSync {
    device_id: String,
    apps: AppAllowList,
    queue: VecDeque<Notice>,
    /// `(id, app id)` handed to the sink and not withdrawn, oldest first.
    shown: VecDeque<(String, String)>,
    /// Ids to take down at the next flush; at most `MAX_SHOWN_TRACKED`.
    pending_withdraw: Vec<String>,
    global: Window,
    per_app: HashMap<String, Window>,
    stats: Stats,
}

impl std::fmt::Debug for NoticeSync {
    /// Counts only: ids and app ids say what a person uses.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoticeSync")
            .field("allowed_apps", &self.apps.len())
            .field("queued", &self.queue.len())
            .field("shown", &self.shown.len())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl NoticeSync {
    /// Nothing allowed, nothing queued.
    pub fn new(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_string(),
            apps: AppAllowList::new(),
            queue: VecDeque::new(),
            shown: VecDeque::new(),
            pending_withdraw: Vec::new(),
            global: Window::default(),
            per_app: HashMap::new(),
            stats: Stats::default(),
        }
    }

    pub fn apps(&self) -> &AppAllowList {
        &self.apps
    }

    /// Allow one app (see [`AppAllowList::allow`]).
    pub fn allow_app(&mut self, app_id: &str) -> Result<(), AllowError> {
        self.apps.allow(app_id)
    }

    /// Stop allowing an app. Its queued notices are dropped, and what it
    /// already put on screen is taken down on the next [`flush`](Self::flush).
    pub fn disallow_app(&mut self, app_id: &str) -> bool {
        self.queue.retain(|n| n.app_id() != app_id);
        self.per_app.remove(app_id);
        let gone: Vec<String> = self
            .shown
            .iter()
            .filter(|(_, app)| app == app_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.take_down(&id);
        }
        self.apps.disallow(app_id)
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// How many notices wait in the queue.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// Take a message from the phone. Checked in this order: the grant, the
    /// message's shape, the allow list, the rate limits. A withdraw needs the
    /// grant too, but no allow-list entry and is not rate limited.
    pub fn handle(
        &mut self,
        abilities: &Abilities,
        msg: NoticeMessage,
        now: Millis,
    ) -> Result<Accepted, Dropped> {
        if !abilities.is_granted(&self.device_id, Ability::Notices) {
            self.stats.not_granted += 1;
            return Err(Dropped::NotGranted);
        }
        match msg {
            NoticeMessage::Withdraw { id } => Ok(self.withdraw_id(&id)),
            NoticeMessage::Post(raw) => self.post(&raw, now),
        }
    }

    fn post(&mut self, raw: &RawNotice, now: Millis) -> Result<Accepted, Dropped> {
        let notice = sanitize(raw).map_err(|e| {
            self.stats.invalid += 1;
            Dropped::Invalid(e)
        })?;
        if !self.apps.is_allowed(notice.app_id()) {
            self.stats.unknown_app += 1;
            return Err(Dropped::UnknownApp);
        }
        let app_ok = self
            .per_app
            .entry(notice.app_id().to_string())
            .or_default()
            .has_room(now, RATE_WINDOW_MS, PER_APP_RATE_MAX);
        let global_ok = self.global.has_room(now, RATE_WINDOW_MS, GLOBAL_RATE_MAX);
        if !(app_ok && global_ok) {
            self.stats.rate_limited += 1;
            self.prune_idle(now);
            return Err(Dropped::RateLimited);
        }
        self.global.record(now);
        if let Some(w) = self.per_app.get_mut(notice.app_id()) {
            w.record(now);
        }
        if let Some(slot) = self.queue.iter_mut().find(|n| n.id() == notice.id()) {
            *slot = notice;
            return Ok(Accepted::Replaced);
        }
        let evicted = self.queue.len() >= MAX_QUEUE;
        if evicted {
            self.queue.pop_front();
            self.stats.queue_overflow += 1;
        }
        self.queue.push_back(notice);
        Ok(Accepted::Queued { evicted })
    }

    /// Forget rate windows of apps with nothing recent, so the map cannot
    /// outgrow the allow list's use.
    fn prune_idle(&mut self, now: Millis) {
        self.per_app
            .retain(|app, w| self.apps.is_allowed(app) && !w.is_idle(now, RATE_WINDOW_MS));
    }

    fn withdraw_id(&mut self, id: &str) -> Accepted {
        let before = self.queue.len();
        self.queue.retain(|n| n.id() != id);
        let was_queued = self.queue.len() != before;
        let was_shown = self.take_down(id);
        if was_queued || was_shown {
            Accepted::Withdrawn
        } else {
            Accepted::NothingToWithdraw
        }
    }

    /// Mark a shown id for withdrawal at the next flush.
    fn take_down(&mut self, id: &str) -> bool {
        let before = self.shown.len();
        self.shown.retain(|(shown_id, _)| shown_id != id);
        if self.shown.len() == before {
            return false;
        }
        self.pending_withdraw.push(id.to_string());
        true
    }

    /// Hand to the sink what is waiting: first the withdrawals, then the
    /// queued notices, oldest first. If the grant was revoked meanwhile,
    /// nothing is shown, the queue is emptied and everything on screen is
    /// withdrawn. A notice the sink fails on is dropped and counted.
    pub fn flush(
        &mut self,
        abilities: &Abilities,
        sink: &impl NoticeSink,
        _now: Millis,
    ) -> FlushReport {
        if !abilities.is_granted(&self.device_id, Ability::Notices) {
            self.stats.not_granted += self.queue.len() as u64;
            self.close(sink);
            return FlushReport::default();
        }
        for id in std::mem::take(&mut self.pending_withdraw) {
            let _ = sink.withdraw(&id);
        }
        let mut report = FlushReport::default();
        while let Some(notice) = self.queue.pop_front() {
            if !self.apps.is_allowed(notice.app_id()) {
                self.stats.unknown_app += 1;
                continue;
            }
            match sink.show(&notice) {
                Ok(()) => {
                    report.shown += 1;
                    self.remember_shown(&notice);
                }
                Err(_) => {
                    report.failed += 1;
                    self.stats.sink_failed += 1;
                }
            }
        }
        report
    }

    fn remember_shown(&mut self, notice: &Notice) {
        self.shown.retain(|(id, _)| id != notice.id());
        if self.shown.len() >= MAX_SHOWN_TRACKED {
            self.shown.pop_front();
        }
        self.shown
            .push_back((notice.id().to_string(), notice.app_id().to_string()));
    }

    /// The session ended or the grant was stopped: drop everything queued and
    /// take down everything shown. The allow list stays; it belongs to the
    /// person's settings, not to the session.
    pub fn close(&mut self, sink: &impl NoticeSink) {
        self.queue.clear();
        self.global = Window::default();
        self.per_app.clear();
        for id in std::mem::take(&mut self.pending_withdraw) {
            let _ = sink.withdraw(&id);
        }
        for (id, _) in std::mem::take(&mut self.shown) {
            let _ = sink.withdraw(&id);
        }
    }
}
