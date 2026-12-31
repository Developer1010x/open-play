//! The question: one job at a time is received and then waits for a person's
//! answer. Nothing here accepts a job: a job leaves the waiting state only
//! through [`Gate::answer`] or when the device that sent it cancels it.
//!
//! No timer accepts, and no timer answers at all: a job nobody answers stays
//! asked, and while it is, every other job is turned away as busy. A refusal
//! starts a cooldown for the [`Origin`] it came from (the pattern of the
//! receiver's `net/gate.rs`), and so does a sender that cancels a job it was
//! asked about. Whoever they come from, two questions are never closer than
//! [`MIN_QUESTION_GAP`], so that a person is not flooded with them.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a job made with Create-Job may hold the one place without its
/// document starting to arrive. After that the next job takes the place.
pub const CREATE_WAIT: Duration = Duration::from_secs(30);

/// The shortest time between one question and the next job being taken,
/// whichever addresses they come from.
pub const MIN_QUESTION_GAP: Duration = Duration::from_secs(5);

/// How many finished jobs are remembered, to answer Get-Job-Attributes.
const HISTORY: usize = 32;

/// Who a limit counts against: an IPv4 address, or the /64 network of an
/// IPv6 address (a device chooses the other 64 bits as it likes, so one
/// device has as many IPv6 addresses as it wants). For a link-local IPv6
/// address the network interface it came in on is part of it. Two origins
/// are equal when a limit should treat them as one sender.
#[derive(Debug, Clone, Copy)]
pub struct Origin {
    /// The exact address, to show and to log.
    pub address: IpAddr,
    network: IpAddr,
    scope: u32,
}

impl Origin {
    pub fn of(peer: SocketAddr) -> Self {
        // An IPv4 device on a dual-stack socket is its IPv4 address.
        let address = peer.ip().to_canonical();
        let (network, scope) = match address {
            IpAddr::V4(_) => (address, 0),
            IpAddr::V6(v6) => {
                let network = Ipv6Addr::from(u128::from(v6) & (!0u128 << 64));
                // fe80::/10 means something on one interface only.
                let link_local = v6.segments()[0] & 0xffc0 == 0xfe80;
                let scope = match peer {
                    SocketAddr::V6(peer) if link_local => peer.scope_id(),
                    _ => 0,
                };
                (IpAddr::V6(network), scope)
            }
        };
        Self {
            address,
            network,
            scope,
        }
    }
}

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        (self.network, self.scope) == (other.network, other.scope)
    }
}

impl Eq for Origin {}

impl Hash for Origin {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.network, self.scope).hash(state);
    }
}

/// The number the printer gives a job. Counts from 1 in every run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobId(pub i32);

/// A `document-format` that is not one of the kinds taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotTaken;

/// The two kinds of document taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Jpeg,
}

impl Format {
    /// The kind, from the first bytes of the document and nothing else.
    pub fn from_magic(start: &[u8]) -> Option<Self> {
        if start.starts_with(b"%PDF-") {
            Some(Self::Pdf)
        } else if start.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Self::Jpeg)
        } else {
            None
        }
    }

    /// The kind a request names with `document-format`. `Ok(None)`: it names
    /// none, or says "look at the bytes". `Err`: a kind that is not taken.
    pub fn from_declared(mime: Option<&str>) -> Result<Option<Self>, NotTaken> {
        match mime.map(str::to_ascii_lowercase).as_deref() {
            None | Some(crate::printer::ANY_FORMAT) => Ok(None),
            Some(crate::printer::PDF) => Ok(Some(Self::Pdf)),
            Some(crate::printer::JPEG) => Ok(Some(Self::Jpeg)),
            Some(_) => Err(NotTaken),
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Pdf => crate::printer::PDF,
            Self::Jpeg => crate::printer::JPEG,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Jpeg => "jpg",
        }
    }
}

/// What the caller shows a person. The job is saved only if the person
/// accepts it.
#[derive(Clone, PartialEq, Eq)]
pub struct Question {
    pub id: JobId,
    /// Where the job came from. Any device on the network can print, and the
    /// address is all that is known about it.
    pub address: IpAddr,
    pub format: Format,
    /// The size of the document in bytes.
    pub size: u64,
    /// Not public: the name is read through [`Question::name_line`], which
    /// says whose word it is.
    name: String,
}

impl Question {
    /// The line to show for the name, as one piece of text:
    /// `Name chosen by the sender: Holiday.pdf`. The name is the file name
    /// the job would be saved under (before " (1)" is added if that name is
    /// taken): the sender's job name if it is a safe file name, else
    /// "Printed <date>". The sender chose it, so it proves nothing about
    /// what the document is or who sent it, and the line says so.
    pub fn name_line(&self) -> String {
        format!("{NAME_LABEL}{}", self.name)
    }
}

/// How [`Question::name_line`] starts.
pub const NAME_LABEL: &str = "Name chosen by the sender: ";

/// Without the name: it is the sender's text, and a `{:?}` ends up in logs.
impl fmt::Debug for Question {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Question")
            .field("id", &self.id)
            .field("address", &self.address)
            .field("format", &self.format)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    /// Made, its document not yet here in full.
    Incoming,
    /// Received and waiting for the answer.
    Held,
    Saved,
    Refused,
    /// Cancelled by the device that sent it.
    Canceled,
    /// Given up: a bad document, a lost connection, a save that failed.
    Aborted,
}

impl JobState {
    /// The IPP `job-state` number and `job-state-reasons` keyword.
    pub fn ipp(self) -> (i32, &'static str) {
        match self {
            Self::Incoming => (3, "job-incoming"),
            Self::Held => (4, "job-hold-until-specified"),
            Self::Saved => (9, "job-completed-successfully"),
            Self::Refused => (7, "job-canceled-at-device"),
            Self::Canceled => (7, "job-canceled-by-user"),
            Self::Aborted => (8, "aborted-by-system"),
        }
    }

    fn is_over(self) -> bool {
        !matches!(self, Self::Incoming | Self::Held)
    }
}

/// A received document that waits for its answer.
#[derive(Clone, PartialEq, Eq)]
pub struct Held {
    /// The file in the spool folder.
    pub path: PathBuf,
    pub format: Format,
    pub size: u64,
    pub name: String,
}

/// Without the name, as for [`Question`].
impl fmt::Debug for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Held")
            .field("path", &self.path)
            .field("format", &self.format)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Why a new job is turned away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Another job is being received or waits for its answer.
    Busy,
    /// A job from this address was refused a moment ago.
    Cooldown,
    /// A question was raised a moment ago; see [`MIN_QUESTION_GAP`].
    TooSoon,
}

/// What the Print Inbox is doing: the one thing the caller has to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The one place is free.
    Free,
    /// A job from `address` holds the place and is not here in full yet.
    /// Other jobs are turned away meanwhile. Nothing to answer.
    Receiving { address: IpAddr },
    /// A job waits for a person's answer.
    Asked(Question),
}

/// Why a request about a job is turned away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobError {
    /// No such job, or a job from another address.
    NotFound,
    /// The job is not in a state where this can be done.
    NotPossible,
}

/// What Cancel-Job took away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canceled {
    /// The spooled file to delete, if the job was already asked. A job still
    /// arriving has its file deleted by the task that writes it.
    pub held: Option<PathBuf>,
}

#[derive(Debug)]
enum Phase {
    Created { since: Instant },
    Spooling,
    Asked(Held),
}

#[derive(Debug)]
struct Slot {
    id: JobId,
    address: Origin,
    phase: Phase,
}

struct Cooldown {
    until: Instant,
    delay: Duration,
    last: Instant,
}

/// The state of the one place and of the cooldowns.
pub struct Gate {
    slot: Option<Slot>,
    question_gap: Duration,
    last_question: Option<Instant>,
    questions: u64,
    last_id: i32,
    history: VecDeque<(JobId, Origin, JobState)>,
    cooldowns: HashMap<Origin, Cooldown>,
}

impl Gate {
    /// `question_gap` is [`MIN_QUESTION_GAP`], or less in a test.
    pub fn new(question_gap: Duration) -> Self {
        Self {
            slot: None,
            question_gap,
            last_question: None,
            questions: 0,
            last_id: 0,
            history: VecDeque::new(),
            cooldowns: HashMap::new(),
        }
    }

    /// What the caller shows now.
    pub fn view(&self) -> State {
        match &self.slot {
            Some(Slot {
                id,
                address,
                phase: Phase::Asked(held),
            }) => State::Asked(Question {
                id: *id,
                address: address.address,
                format: held.format,
                size: held.size,
                name: held.name.clone(),
            }),
            Some(slot) => State::Receiving {
                address: slot.address.address,
            },
            None => State::Free,
        }
    }

    /// How many questions were raised since the start.
    pub fn questions(&self) -> u64 {
        self.questions
    }

    /// True while a job holds the place.
    pub fn is_busy(&self) -> bool {
        self.slot.is_some()
    }

    /// Whether a new job from `ip` would be taken now.
    pub fn would_take(&self, ip: Origin, now: Instant) -> Result<(), Refused> {
        if self.in_cooldown(ip, now) {
            return Err(Refused::Cooldown);
        }
        match &self.slot {
            Some(Slot {
                phase: Phase::Created { since },
                ..
            }) if now.duration_since(*since) >= CREATE_WAIT => {}
            Some(_) => return Err(Refused::Busy),
            None => {}
        }
        match self.last_question {
            Some(at) if now.duration_since(at) < self.question_gap => Err(Refused::TooSoon),
            _ => Ok(()),
        }
    }

    /// Takes the place for a new job from `ip`. `with_document`: its document
    /// follows in the same request (Print-Job); otherwise it was only made
    /// (Create-Job) and has [`CREATE_WAIT`] to start sending.
    pub fn reserve(
        &mut self,
        ip: Origin,
        now: Instant,
        with_document: bool,
    ) -> Result<JobId, Refused> {
        self.would_take(ip, now)?;
        // Only a job that was made and then left alone can still be here.
        if let Some(stale) = self.slot.take() {
            self.give_up(stale, now);
        }
        self.last_id = if self.last_id == i32::MAX {
            1
        } else {
            self.last_id + 1
        };
        let id = JobId(self.last_id);
        let phase = if with_document {
            Phase::Spooling
        } else {
            Phase::Created { since: now }
        };
        self.slot = Some(Slot {
            id,
            address: ip,
            phase,
        });
        Ok(id)
    }

    /// The document of a job made with Create-Job starts to arrive.
    pub fn start_document(&mut self, id: JobId, ip: Origin) -> Result<(), JobError> {
        if let Some(slot) = self.slot.as_mut().filter(|s| s.id == id && s.address == ip) {
            return match slot.phase {
                Phase::Created { .. } => {
                    slot.phase = Phase::Spooling;
                    Ok(())
                }
                _ => Err(JobError::NotPossible),
            };
        }
        match self.past(id, ip) {
            Some(_) => Err(JobError::NotPossible),
            None => Err(JobError::NotFound),
        }
    }

    /// The document is in the spool: the job now waits for its answer.
    /// `None`: the job was cancelled meanwhile, and the caller deletes the
    /// file.
    pub fn hold(&mut self, id: JobId, held: Held, now: Instant) -> Option<Question> {
        let slot = self.slot.as_mut().filter(|s| s.id == id)?;
        if !matches!(slot.phase, Phase::Spooling) {
            return None;
        }
        let question = Question {
            id,
            address: slot.address.address,
            format: held.format,
            size: held.size,
            name: held.name.clone(),
        };
        slot.phase = Phase::Asked(held);
        self.last_question = Some(now);
        self.questions += 1;
        Some(question)
    }

    /// Receiving the job failed. Does nothing to a job that is already asked.
    ///
    /// The sender held the one place for nothing, so it gets the same
    /// cooldown as a refused one: without it, a device could keep the place
    /// by sending one bad or unfinished job after another.
    pub fn abort(&mut self, id: JobId, now: Instant) {
        if let Some(slot) = self
            .slot
            .take_if(|s| s.id == id && !matches!(s.phase, Phase::Asked(_)))
        {
            self.give_up(slot, now);
        }
    }

    /// [`CREATE_WAIT`] is over for job `id`: if it was made and its document
    /// has still not started to arrive, it gives the place up, with a
    /// cooldown for its sender.
    pub fn expire_created(&mut self, id: JobId, now: Instant) {
        if let Some(slot) = self
            .slot
            .take_if(|s| s.id == id && matches!(s.phase, Phase::Created { .. }))
        {
            self.give_up(slot, now);
        }
    }

    fn give_up(&mut self, slot: Slot, now: Instant) {
        self.remember(slot.id, slot.address, JobState::Aborted);
        self.start_cooldown(slot.address, now);
    }

    /// Cancel-Job from `ip`. Only the address a job came from can cancel it.
    /// Taking back a job a person was already asked about starts the same
    /// cooldown as a refusal.
    pub fn cancel(&mut self, id: JobId, ip: Origin, now: Instant) -> Result<Canceled, JobError> {
        match self.slot.take_if(|s| s.id == id && s.address == ip) {
            Some(slot) => {
                self.remember(slot.id, slot.address, JobState::Canceled);
                let held = match slot.phase {
                    Phase::Asked(held) => {
                        self.start_cooldown(slot.address, now);
                        Some(held.path)
                    }
                    _ => None,
                };
                Ok(Canceled { held })
            }
            None if self.past(id, ip).is_some() => Err(JobError::NotPossible),
            None => Err(JobError::NotFound),
        }
    }

    /// The person's answer for job `id`. `None`: no such job waits for an
    /// answer (never asked, answered already, or cancelled by its sender).
    /// A refusal starts a cooldown for the sender's address. An accepted job
    /// is remembered as saved; see [`Gate::save_failed`].
    pub fn answer(&mut self, id: JobId, accept: bool, now: Instant) -> Option<Held> {
        let slot = self
            .slot
            .take_if(|s| s.id == id && matches!(s.phase, Phase::Asked(_)))?;
        let Phase::Asked(held) = slot.phase else {
            return None;
        };
        if accept {
            self.remember(id, slot.address, JobState::Saved);
        } else {
            self.remember(id, slot.address, JobState::Refused);
            self.start_cooldown(slot.address, now);
        }
        Some(held)
    }

    /// An accepted job could not be saved.
    pub fn save_failed(&mut self, id: JobId) {
        if let Some(entry) = self.history.iter_mut().find(|(i, _, _)| *i == id) {
            entry.2 = JobState::Aborted;
        }
    }

    /// The state of job `id`, for the address it came from only.
    pub fn state(&self, id: JobId, ip: Origin) -> Option<JobState> {
        self.jobs(ip)
            .into_iter()
            .find(|(i, _)| *i == id)
            .map(|(_, s)| s)
    }

    /// The jobs that came from `ip`, oldest first.
    pub fn jobs(&self, ip: Origin) -> Vec<(JobId, JobState)> {
        let mut jobs: Vec<_> = self
            .history
            .iter()
            .filter(|(_, address, _)| *address == ip)
            .map(|(id, _, state)| (*id, *state))
            .collect();
        if let Some(slot) = self.slot.as_ref().filter(|s| s.address == ip) {
            let state = match slot.phase {
                Phase::Asked(_) => JobState::Held,
                _ => JobState::Incoming,
            };
            jobs.push((slot.id, state));
        }
        jobs
    }

    /// The spooled file of the job that waits for its answer, if any.
    pub fn held_path(&self) -> Option<&PathBuf> {
        match &self.slot.as_ref()?.phase {
            Phase::Asked(held) => Some(&held.path),
            _ => None,
        }
    }

    fn past(&self, id: JobId, ip: Origin) -> Option<JobState> {
        self.state(id, ip).filter(|s| s.is_over())
    }

    fn remember(&mut self, id: JobId, address: Origin, state: JobState) {
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back((id, address, state));
    }

    pub fn in_cooldown(&self, ip: Origin, now: Instant) -> bool {
        self.cooldowns.get(&ip).is_some_and(|c| now < c.until)
    }

    /// 10 s after a refusal, a cancelled question or a job given up, doubling
    /// on each repeat up to 2 minutes. An entry
    /// is forgotten after 10 minutes without a refusal. The table is capped,
    /// and a full table drops the entry which expires first (that only lifts
    /// a refusal).
    fn start_cooldown(&mut self, ip: Origin, now: Instant) {
        const FIRST: Duration = Duration::from_secs(10);
        const MAX: Duration = Duration::from_secs(120);
        const FORGET_AFTER: Duration = Duration::from_secs(600);
        const MAX_ENTRIES: usize = 64;

        self.cooldowns
            .retain(|_, c| now.duration_since(c.last) < FORGET_AFTER);
        if self.cooldowns.len() >= MAX_ENTRIES && !self.cooldowns.contains_key(&ip) {
            if let Some(oldest) = self
                .cooldowns
                .iter()
                .min_by_key(|(_, c)| c.until)
                .map(|(ip, _)| *ip)
            {
                self.cooldowns.remove(&oldest);
            }
        }
        let delay = self
            .cooldowns
            .get(&ip)
            .map_or(FIRST, |c| (c.delay * 2).min(MAX));
        self.cooldowns.insert(
            ip,
            Cooldown {
                until: now + delay,
                delay,
                last: now,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(last: u8) -> Origin {
        Origin::of(SocketAddr::from(([192, 168, 1, last], 50_000)))
    }

    fn v6(address: &str, scope: u32) -> Origin {
        let address: Ipv6Addr = address.parse().unwrap();
        Origin::of(SocketAddr::V6(std::net::SocketAddrV6::new(
            address, 50_000, 0, scope,
        )))
    }

    fn held() -> Held {
        Held {
            path: PathBuf::from("spool/job-1.spool"),
            format: Format::Pdf,
            size: 9,
            name: "a.pdf".into(),
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_kind_comes_from_the_first_bytes() {
        assert_eq!(Format::from_magic(b"%PDF-1.7\n"), Some(Format::Pdf));
        assert_eq!(
            Format::from_magic(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(Format::Jpeg)
        );
        for other in [
            &b""[..],
            b"%PDF",
            b"%pdf-1.7",
            b" %PDF-",
            b"<html>",
            b"PK\x03\x04",
            b"MZ",
            b"#!/bin/sh",
            &[0xff, 0xd8],
        ] {
            assert_eq!(Format::from_magic(other), None, "{other:?}");
        }
    }

    #[test]
    fn only_three_declared_kinds_are_taken() {
        assert_eq!(Format::from_declared(None), Ok(None));
        assert_eq!(
            Format::from_declared(Some("application/octet-stream")),
            Ok(None)
        );
        assert_eq!(
            Format::from_declared(Some("Application/PDF")),
            Ok(Some(Format::Pdf))
        );
        assert_eq!(
            Format::from_declared(Some("image/jpeg")),
            Ok(Some(Format::Jpeg))
        );
        for other in [
            "image/urf",
            "image/pwg-raster",
            "application/postscript",
            "text/html",
            "",
        ] {
            assert_eq!(Format::from_declared(Some(other)), Err(NotTaken), "{other}");
        }
    }

    #[test]
    fn one_job_at_a_time() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let first = gate.reserve(ip(1), now, true).unwrap();
        assert_eq!(gate.reserve(ip(2), now, true), Err(Refused::Busy));
        assert_eq!(gate.reserve(ip(1), now, false), Err(Refused::Busy));
        assert!(gate.hold(first, held(), now).is_some());
        assert_eq!(gate.reserve(ip(2), now, true), Err(Refused::Busy));
        assert!(gate.answer(first, true, now).is_some());
        let second = gate.reserve(ip(2), now, true).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn a_job_nobody_answers_stays_asked_however_long() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.hold(id, held(), now).unwrap();
        let much_later = now + Duration::from_secs(10 * 365 * 24 * 3600);
        assert_eq!(gate.reserve(ip(2), much_later, true), Err(Refused::Busy));
        assert_eq!(gate.reserve(ip(2), much_later, false), Err(Refused::Busy));
        assert_eq!(gate.would_take(ip(1), much_later), Err(Refused::Busy));
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Held));
        assert!(gate.held_path().is_some());
    }

    #[test]
    fn only_an_asked_job_can_be_answered_and_only_once() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        assert_eq!(gate.answer(JobId(1), true, now), None);
        let id = gate.reserve(ip(1), now, true).unwrap();
        // Still arriving: there is nothing to accept yet.
        assert_eq!(gate.answer(id, true, now), None);
        gate.hold(id, held(), now).unwrap();
        assert_eq!(gate.answer(JobId(id.0 + 1), true, now), None);
        assert_eq!(gate.answer(id, true, now), Some(held()));
        assert_eq!(gate.answer(id, true, now), None);
        assert_eq!(gate.answer(id, false, now), None);
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Saved));
        gate.save_failed(id);
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Aborted));
    }

    #[test]
    fn a_refusal_starts_a_cooldown_for_that_address_only() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.hold(id, held(), now).unwrap();
        assert!(gate.answer(id, false, now).is_some());
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Refused));
        assert_eq!(
            gate.reserve(ip(1), now + 9 * SECOND, true),
            Err(Refused::Cooldown)
        );
        assert_eq!(
            gate.reserve(ip(1), now + 9 * SECOND, false),
            Err(Refused::Cooldown)
        );
        let other = gate.reserve(ip(2), now + 9 * SECOND, true).unwrap();
        gate.abort(other, now);
        assert!(gate.reserve(ip(1), now + 10 * SECOND, true).is_ok());
    }

    #[test]
    fn the_cooldown_doubles_up_to_two_minutes() {
        let mut now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        for expected in [10, 20, 40, 80, 120, 120] {
            let id = gate.reserve(ip(1), now, true).unwrap();
            gate.hold(id, held(), now).unwrap();
            gate.answer(id, false, now).unwrap();
            assert!(
                gate.in_cooldown(ip(1), now + (expected - 1) * SECOND),
                "{expected}"
            );
            assert!(
                !gate.in_cooldown(ip(1), now + expected * SECOND),
                "{expected}"
            );
            now += expected * SECOND;
        }
    }

    #[test]
    fn questions_keep_a_gap_whoever_they_come_from() {
        let now = Instant::now();
        let mut gate = Gate::new(MIN_QUESTION_GAP);
        let id = gate.reserve(ip(1), now, true).unwrap();
        // The gap counts from the question, not from the job's start.
        let asked = now + 60 * SECOND;
        gate.hold(id, held(), asked).unwrap();
        assert_eq!(gate.questions(), 1);
        gate.answer(id, true, asked).unwrap();
        let just_before = asked + MIN_QUESTION_GAP - SECOND;
        for with_document in [true, false] {
            assert_eq!(
                gate.reserve(ip(2), just_before, with_document),
                Err(Refused::TooSoon)
            );
            assert_eq!(
                gate.reserve(ip(1), just_before, with_document),
                Err(Refused::TooSoon)
            );
        }
        assert_eq!(gate.would_take(ip(2), just_before), Err(Refused::TooSoon));
        assert!(gate.reserve(ip(2), asked + MIN_QUESTION_GAP, true).is_ok());
    }

    #[test]
    fn the_view_is_the_question_while_one_waits() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        assert_eq!(gate.view(), State::Free);
        let made = gate.reserve(ip(1), now, false).unwrap();
        let receiving = State::Receiving {
            address: ip(1).address,
        };
        assert_eq!(gate.view(), receiving);
        gate.cancel(made, ip(1), now).unwrap();
        assert_eq!(gate.view(), State::Free);
        let id = gate.reserve(ip(1), now, true).unwrap();
        assert_eq!(gate.view(), receiving);
        let question = gate.hold(id, held(), now).unwrap();
        assert_eq!(gate.view(), State::Asked(question));
        gate.answer(id, false, now).unwrap();
        assert_eq!(gate.view(), State::Free);
    }

    #[test]
    fn a_refusal_covers_the_whole_ipv6_network_of_the_sender() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let first = v6("2001:db8:1:2::1", 0);
        let id = gate.reserve(first, now, true).unwrap();
        let question = gate.hold(id, held(), now).unwrap();
        // The question shows the exact address.
        assert_eq!(
            question.address,
            "2001:db8:1:2::1".parse::<IpAddr>().unwrap()
        );
        gate.answer(id, false, now).unwrap();
        assert!(gate.in_cooldown(v6("2001:db8:1:2:aaaa:bbbb:cccc:dddd", 0), now));
        assert!(gate.in_cooldown(v6("2001:db8:1:2::1", 7), now));
        assert!(!gate.in_cooldown(v6("2001:db8:1:3::1", 0), now));
        assert!(!gate.in_cooldown(v6("2001:db8:1::1", 0), now));
    }

    #[test]
    fn origins_are_an_ipv4_address_or_an_ipv6_network() {
        assert_eq!(ip(1), ip(1));
        assert_ne!(ip(1), ip(2));
        // IPv4 seen through a dual-stack socket is the IPv4 address.
        assert_eq!(v6("::ffff:192.168.1.1", 0), ip(1));
        assert_eq!(v6("::ffff:192.168.1.1", 0).address, ip(1).address);
        assert_ne!(v6("::ffff:192.168.1.2", 0), ip(1));
        // Link-local: the same network on another interface is someone else.
        assert_eq!(v6("fe80::1", 4), v6("fe80::aaaa:bbbb", 4));
        assert_ne!(v6("fe80::1", 4), v6("fe80::1", 5));
        assert_eq!(v6("febf::1", 4), v6("febf::2", 4));
        assert_ne!(v6("febf::1", 4), v6("febf::1", 5));
        // Not link-local: the scope is not looked at.
        assert_eq!(v6("fec0::1", 4), v6("fec0::2", 5));
        // Equal origins are one key.
        let mut counts = HashMap::new();
        *counts.entry(v6("2001:db8::1", 0)).or_insert(0) += 1;
        *counts.entry(v6("2001:db8::2", 0)).or_insert(0) += 1;
        assert_eq!(counts.len(), 1);
    }

    #[test]
    fn a_job_given_up_slows_its_sender_down() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.abort(id, now);
        assert!(gate.in_cooldown(ip(1), now));
    }

    #[test]
    fn a_made_job_left_alone_slows_its_sender_down() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        gate.reserve(ip(1), now, false).unwrap();
        gate.reserve(ip(2), now + CREATE_WAIT, true).unwrap();
        assert!(gate.in_cooldown(ip(1), now + CREATE_WAIT));
    }

    #[test]
    fn the_wait_for_a_document_ends_only_a_job_that_is_still_waiting() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let made = gate.reserve(ip(1), now, false).unwrap();
        gate.expire_created(JobId(made.0 + 1), now);
        assert!(gate.is_busy());
        gate.expire_created(made, now);
        assert!(!gate.is_busy());
        assert_eq!(gate.state(made, ip(1)), Some(JobState::Aborted));
        assert!(gate.in_cooldown(ip(1), now));

        // A job whose document came in time is left alone.
        let made = gate.reserve(ip(2), now, false).unwrap();
        gate.start_document(made, ip(2)).unwrap();
        gate.expire_created(made, now);
        assert_eq!(gate.state(made, ip(2)), Some(JobState::Incoming));
        gate.hold(made, held(), now).unwrap();
        gate.expire_created(made, now);
        assert_eq!(gate.state(made, ip(2)), Some(JobState::Held));
        assert!(!gate.in_cooldown(ip(2), now));
    }

    #[test]
    fn a_job_cancelled_before_anyone_was_asked_starts_no_cooldown() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.cancel(id, ip(1), now).unwrap();
        assert!(!gate.in_cooldown(ip(1), now));
    }

    #[test]
    fn debug_output_never_holds_the_job_name() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        let secret = Held {
            name: "Diagnosis Jane Doe.pdf".into(),
            ..held()
        };
        let held_text = format!("{secret:?}");
        let question = gate.hold(id, secret, now).unwrap();
        let texts = [
            held_text,
            format!("{question:?}"),
            format!("{:?}", gate.view()),
        ];
        for text in texts {
            assert!(
                !text.contains("Diagnosis") && !text.contains("Jane"),
                "{text}"
            );
            // What a log may hold is still there.
            assert!(text.contains("size: 9"), "{text}");
        }
        // The name reaches the caller in one way only, with its label.
        assert_eq!(
            question.name_line(),
            "Name chosen by the sender: Diagnosis Jane Doe.pdf"
        );
    }

    #[test]
    fn accepting_starts_no_cooldown() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.hold(id, held(), now).unwrap();
        gate.answer(id, true, now).unwrap();
        assert!(gate.reserve(ip(1), now, true).is_ok());
    }

    #[test]
    fn a_made_job_with_no_document_gives_the_place_up_after_a_while() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let made = gate.reserve(ip(1), now, false).unwrap();
        assert_eq!(gate.state(made, ip(1)), Some(JobState::Incoming));
        assert_eq!(
            gate.reserve(ip(2), now + CREATE_WAIT - SECOND, true),
            Err(Refused::Busy)
        );
        let next = gate.reserve(ip(2), now + CREATE_WAIT, true).unwrap();
        assert_eq!(gate.state(made, ip(1)), Some(JobState::Aborted));
        assert_eq!(gate.start_document(made, ip(1)), Err(JobError::NotPossible));
        // A job whose document is arriving is never pushed out.
        assert_eq!(
            gate.reserve(ip(1), now + 100 * CREATE_WAIT, true),
            Err(Refused::Busy)
        );
        assert_eq!(gate.state(next, ip(2)), Some(JobState::Incoming));
    }

    #[test]
    fn a_document_goes_only_to_a_made_job_of_the_same_address() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        assert_eq!(
            gate.start_document(JobId(1), ip(1)),
            Err(JobError::NotFound)
        );
        let made = gate.reserve(ip(1), now, false).unwrap();
        assert_eq!(gate.start_document(made, ip(2)), Err(JobError::NotFound));
        assert_eq!(gate.start_document(made, ip(1)), Ok(()));
        assert_eq!(gate.start_document(made, ip(1)), Err(JobError::NotPossible));
        gate.hold(made, held(), now).unwrap();
        assert_eq!(gate.start_document(made, ip(1)), Err(JobError::NotPossible));
    }

    #[test]
    fn only_the_sender_can_cancel_and_a_cancelled_job_cannot_be_accepted() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.hold(id, held(), now).unwrap();
        assert_eq!(gate.cancel(id, ip(2), now), Err(JobError::NotFound));
        assert_eq!(gate.state(id, ip(2)), None);
        assert!(gate.jobs(ip(2)).is_empty());
        assert_eq!(
            gate.cancel(id, ip(1), now),
            Ok(Canceled {
                held: Some(held().path)
            })
        );
        assert_eq!(gate.answer(id, true, now), None);
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Canceled));
        assert_eq!(gate.cancel(id, ip(1), now), Err(JobError::NotPossible));
        assert!(!gate.is_busy());
        // A sender that takes its question back is slowed down like one that
        // was refused: asking and cancelling is a way to flood a person.
        assert!(gate.in_cooldown(ip(1), now));
    }

    #[test]
    fn a_job_cancelled_while_it_arrives_is_never_asked() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        assert_eq!(gate.cancel(id, ip(1), now), Ok(Canceled { held: None }));
        assert_eq!(gate.hold(id, held(), now), None);
        // Nor does its late end disturb the job that took the place.
        let next = gate.reserve(ip(2), now, true).unwrap();
        assert_eq!(gate.hold(id, held(), now), None);
        gate.abort(id, now);
        assert_eq!(gate.state(next, ip(2)), Some(JobState::Incoming));
    }

    #[test]
    fn abort_leaves_an_asked_job_alone() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        let id = gate.reserve(ip(1), now, true).unwrap();
        gate.hold(id, held(), now).unwrap();
        gate.abort(id, now);
        assert_eq!(gate.state(id, ip(1)), Some(JobState::Held));
    }

    #[test]
    fn the_memory_of_finished_jobs_is_bounded() {
        let now = Instant::now();
        let mut gate = Gate::new(Duration::ZERO);
        for _ in 0..HISTORY + 10 {
            let id = gate.reserve(ip(1), now, true).unwrap();
            gate.cancel(id, ip(1), now).unwrap();
        }
        assert_eq!(gate.jobs(ip(1)).len(), HISTORY);
        assert_eq!(gate.state(JobId(1), ip(1)), None);
    }
}
