//! Who may send: one question at a time, answered by a person. An accepted
//! offer lets its address upload once, the files it announced. Nothing here
//! accepts by itself; the times only take a permission away.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::message::OfferedFile;

/// The question for the person at this computer. Nothing is received until
/// [`Question::accept`] is called; a dropped question accepts nothing (the
/// sender is turned away, without the cooldown of a refusal).
///
/// What the sender chose (its name, the file names) can be read only through
/// [`Question::text`], where the name carries its label: a window cannot
/// show the name without saying whose word it is.
pub struct Question {
    id: u64,
    sender_name: Option<String>,
    address: IpAddr,
    files: Vec<OfferedFile>,
    max_bytes: u64,
    answer: oneshot::Sender<bool>,
}

/// Names written out in [`Question::text`]; the rest are counted.
const MAX_NAMES_SHOWN: usize = 10;

impl Question {
    /// Names this question in [`crate::Event::Withdrawn`].
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The address the offer came from.
    pub fn address(&self) -> IpAddr {
        self.address
    }

    /// The person allows this one transfer.
    pub fn accept(self) {
        let _ = self.answer.send(true);
    }

    /// The person refuses. The same address is then refused without a
    /// question for a while.
    pub fn refuse(self) {
        let _ = self.answer.send(false);
    }

    /// The question in words, on one line. The sender's name is in quotes
    /// it cannot close (a `"` or `\` of its own is written `\"` or `\\`)
    /// and is followed by "(name chosen by the sender)". Every file name is
    /// one checked, plain name; a folder is marked as one whose contents are
    /// not listed; past the first names only their number is given.
    pub fn text(&self) -> String {
        let who = match &self.sender_name {
            Some(name) => format!(
                "\"{}\" (name chosen by the sender)",
                name.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            None => "A device that gave no name".to_string(),
        };
        let count = self.files.len();
        let mut names: Vec<String> = self
            .files
            .iter()
            .take(MAX_NAMES_SHOWN)
            .map(|f| {
                if f.is_folder {
                    format!("{} (folder, contents not listed)", f.name)
                } else {
                    f.name.clone()
                }
            })
            .collect();
        if count > MAX_NAMES_SHOWN {
            names.push(format!("and {} more", count - MAX_NAMES_SHOWN));
        }
        format!(
            "{who} at {} wants to send {count} {}: {}. Size not announced; at most {} MiB is taken.",
            self.address,
            if count == 1 { "item" } else { "items" },
            names.join(", "),
            self.max_bytes / (1024 * 1024)
        )
    }
}

impl std::fmt::Debug for Question {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Question {{ id: {}, .. }}", self.id)
    }
}

/// Why an offer got no question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turned {
    /// Another question, permission or upload is open.
    Busy,
    /// A person refused this address a moment ago.
    Cooldown,
}

/// How a question ended.
#[derive(Debug)]
pub enum Outcome {
    Accepted(Vec<OfferedFile>),
    Refused,
    /// Nobody answered in time. Cools the address down like a refusal, so
    /// that asking again and again cannot keep a prompt on the screen.
    TimedOut,
    /// The question was dropped or could not be shown, or the sender left
    /// while it was open.
    Unanswered,
}

enum State {
    Free,
    Asking,
    Granted {
        address: IpAddr,
        files: Vec<OfferedFile>,
        until: Instant,
    },
    Receiving,
}

struct Inner {
    state: State,
    /// Addresses a person refused, and until when they are turned away.
    refused: Vec<(IpAddr, Instant)>,
    /// No question is raised before this, whoever asks.
    quiet_until: Option<Instant>,
    next_id: u64,
}

/// Addresses remembered as refused. More than this and the oldest goes.
const MAX_REFUSED: usize = 256;

/// The one gate of a receiver.
#[derive(Clone)]
pub struct Gate {
    inner: Arc<Mutex<Inner>>,
    grant_time: Duration,
    cooldown: Duration,
    gap: Duration,
}

/// Held while a question is open. Dropped without [`AskTurn::finish`] (the
/// connection went away), the gate is free again and nothing is granted.
pub struct AskTurn {
    gate: Gate,
    address: IpAddr,
    pub id: u64,
    finished: bool,
}

/// Held while an upload runs; the gate is free again when it is dropped.
pub struct UploadTurn {
    gate: Gate,
    pub files: Vec<OfferedFile>,
}

impl Gate {
    pub fn new(grant_time: Duration, cooldown: Duration, gap: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: State::Free,
                refused: Vec::new(),
                quiet_until: None,
                next_id: 1,
            })),
            grant_time,
            cooldown,
            gap,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Nothing panics while the lock is held; if it ever did, the state
        // is still a plain value.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An offer from `address` wants a question.
    pub fn begin_ask(&self, address: IpAddr, now: Instant) -> Result<AskTurn, Turned> {
        let mut g = self.lock();
        g.refused.retain(|(_, until)| *until > now);
        if g.refused.iter().any(|(a, _)| *a == address) {
            return Err(Turned::Cooldown);
        }
        if matches!(g.state, State::Granted { until, .. } if until <= now) {
            g.state = State::Free;
        }
        if !matches!(g.state, State::Free) || g.quiet_until.is_some_and(|until| until > now) {
            return Err(Turned::Busy);
        }
        g.state = State::Asking;
        let id = g.next_id;
        g.next_id += 1;
        Ok(AskTurn {
            gate: self.clone(),
            address,
            id,
            finished: false,
        })
    }

    /// The upload of `address` starts, if a person accepted its offer and
    /// the permission is still fresh. A permission is used once.
    pub fn begin_upload(&self, address: IpAddr, now: Instant) -> Option<UploadTurn> {
        let mut g = self.lock();
        let ok = matches!(&g.state, State::Granted { address: a, until, .. }
            if *a == address && *until > now);
        if !ok {
            return None;
        }
        let State::Granted { files, .. } = std::mem::replace(&mut g.state, State::Receiving) else {
            return None;
        };
        Some(UploadTurn {
            gate: self.clone(),
            files,
        })
    }

    /// Takes back the permission of `address` if it was not used yet: its
    /// sender left before it could be told.
    pub fn revoke(&self, address: IpAddr) {
        let mut g = self.lock();
        if matches!(&g.state, State::Granted { address: a, .. } if *a == address) {
            g.state = State::Free;
        }
    }
}

impl AskTurn {
    /// Records how the question ended.
    pub fn finish(mut self, outcome: Outcome, now: Instant) {
        self.finished = true;
        let mut g = self.gate.lock();
        g.quiet_until = Some(now + self.gate.gap);
        match outcome {
            Outcome::Accepted(files) => {
                g.state = State::Granted {
                    address: self.address,
                    files,
                    until: now + self.gate.grant_time,
                };
            }
            Outcome::Refused | Outcome::TimedOut => {
                g.state = State::Free;
                if g.refused.len() >= MAX_REFUSED {
                    g.refused.remove(0);
                }
                g.refused.push((self.address, now + self.gate.cooldown));
            }
            Outcome::Unanswered => g.state = State::Free,
        }
    }
}

impl Drop for AskTurn {
    fn drop(&mut self) {
        if !self.finished {
            let mut g = self.gate.lock();
            g.state = State::Free;
            g.quiet_until = Some(Instant::now() + self.gate.gap);
        }
    }
}

impl Drop for UploadTurn {
    fn drop(&mut self) {
        self.gate.lock().state = State::Free;
    }
}

/// A question and the end its answer arrives at.
pub fn question(
    id: u64,
    sender_name: Option<String>,
    address: IpAddr,
    files: Vec<OfferedFile>,
    max_bytes: u64,
) -> (Question, oneshot::Receiver<bool>) {
    let (answer, rx) = oneshot::channel();
    (
        Question {
            id,
            sender_name,
            address,
            files,
            max_bytes,
            answer,
        },
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(n: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, n])
    }

    fn files() -> Vec<OfferedFile> {
        vec![OfferedFile {
            name: "a.txt".into(),
            is_folder: false,
        }]
    }

    fn gate() -> Gate {
        Gate::new(
            Duration::from_secs(60),
            Duration::from_secs(30),
            Duration::ZERO,
        )
    }

    #[test]
    fn one_question_at_a_time_and_a_permission_is_used_once() {
        let g = gate();
        let t0 = Instant::now();
        let turn = g.begin_ask(addr(1), t0).unwrap();
        assert_eq!(g.begin_ask(addr(2), t0).err(), Some(Turned::Busy));
        assert_eq!(g.begin_ask(addr(1), t0).err(), Some(Turned::Busy));
        // Nothing is granted while the question is open.
        assert!(g.begin_upload(addr(1), t0).is_none());

        turn.finish(Outcome::Accepted(files()), t0);
        // Still one at a time, and only the asking address may upload.
        assert_eq!(g.begin_ask(addr(2), t0).err(), Some(Turned::Busy));
        assert!(g.begin_upload(addr(2), t0).is_none());
        let up = g.begin_upload(addr(1), t0).unwrap();
        assert_eq!(up.files, files());
        assert!(g.begin_upload(addr(1), t0).is_none());
        assert_eq!(g.begin_ask(addr(2), t0).err(), Some(Turned::Busy));
        drop(up);
        // Used: a second upload needs a second question.
        assert!(g.begin_upload(addr(1), t0).is_none());
        // (The drop took the clock's own time, a moment after `t0`.)
        assert!(g.begin_ask(addr(2), Instant::now()).is_ok());
    }

    #[test]
    fn time_takes_a_permission_away_and_never_gives_one() {
        let g = gate();
        let t0 = Instant::now();
        g.begin_ask(addr(1), t0)
            .unwrap()
            .finish(Outcome::Accepted(files()), t0);
        let late = t0 + Duration::from_secs(60);
        assert!(g.begin_upload(addr(1), late).is_none());
        // The stale permission does not block the next offer.
        let turn = g.begin_ask(addr(2), late).unwrap();
        // However long a question stays open, nothing is granted.
        let far = late + Duration::from_secs(365 * 24 * 3600);
        assert!(g.begin_upload(addr(2), far).is_none());
        turn.finish(Outcome::Unanswered, far);
        assert!(g.begin_upload(addr(2), far).is_none());
        // Unanswered is not a refusal: no cooldown.
        assert!(g.begin_ask(addr(2), far).is_ok());
    }

    #[test]
    fn a_refused_address_is_turned_away_for_a_while() {
        let g = gate();
        let t0 = Instant::now();
        g.begin_ask(addr(1), t0)
            .unwrap()
            .finish(Outcome::Refused, t0);
        assert!(g.begin_upload(addr(1), t0).is_none());
        assert_eq!(g.begin_ask(addr(1), t0).err(), Some(Turned::Cooldown));
        let soon = t0 + Duration::from_secs(29);
        assert_eq!(g.begin_ask(addr(1), soon).err(), Some(Turned::Cooldown));
        // Another address is not held back by it.
        drop(g.begin_ask(addr(2), soon).unwrap());
        assert!(g.begin_ask(addr(1), t0 + Duration::from_secs(30)).is_ok());
    }

    #[test]
    fn an_unanswered_question_cools_down_and_a_left_one_does_not() {
        let g = gate();
        let t0 = Instant::now();
        g.begin_ask(addr(1), t0)
            .unwrap()
            .finish(Outcome::TimedOut, t0);
        assert_eq!(g.begin_ask(addr(1), t0).err(), Some(Turned::Cooldown));
        g.begin_ask(addr(2), t0)
            .unwrap()
            .finish(Outcome::Unanswered, t0);
        assert!(g.begin_ask(addr(2), t0).is_ok());
    }

    #[test]
    fn a_gap_follows_every_question_for_every_address() {
        let g = Gate::new(
            Duration::from_secs(60),
            Duration::from_secs(30),
            Duration::from_secs(3),
        );
        let t0 = Instant::now();
        g.begin_ask(addr(1), t0)
            .unwrap()
            .finish(Outcome::Unanswered, t0);
        let soon = t0 + Duration::from_secs(2);
        assert_eq!(g.begin_ask(addr(1), soon).err(), Some(Turned::Busy));
        assert_eq!(g.begin_ask(addr(2), soon).err(), Some(Turned::Busy));
        assert!(g.begin_upload(addr(1), soon).is_none());
        let later = t0 + Duration::from_secs(3);
        // An accepted question starts a gap too; it does not hold the upload up.
        g.begin_ask(addr(2), later)
            .unwrap()
            .finish(Outcome::Accepted(files()), later);
        drop(g.begin_upload(addr(2), later).unwrap());
        assert_eq!(g.begin_ask(addr(1), later).err(), Some(Turned::Busy));
        assert!(g.begin_ask(addr(1), later + Duration::from_secs(3)).is_ok());
    }

    #[test]
    fn a_permission_can_be_taken_back_only_by_its_own_address() {
        let g = gate();
        let t0 = Instant::now();
        g.begin_ask(addr(1), t0)
            .unwrap()
            .finish(Outcome::Accepted(files()), t0);
        g.revoke(addr(2));
        g.revoke(addr(1));
        assert!(g.begin_upload(addr(1), t0).is_none());
        // (The drop took the clock's own time, a moment after `t0`.)
        assert!(g.begin_ask(addr(2), Instant::now()).is_ok());
    }

    #[test]
    fn a_question_whose_connection_went_away_frees_the_gate() {
        let g = gate();
        let t0 = Instant::now();
        drop(g.begin_ask(addr(1), t0).unwrap());
        assert!(g.begin_upload(addr(1), t0).is_none());
        // (The drop took the clock's own time, a moment after `t0`.)
        assert!(g.begin_ask(addr(2), Instant::now()).is_ok());
    }

    #[test]
    fn the_refused_list_is_bounded() {
        let g = gate();
        let t0 = Instant::now();
        for n in 0..(MAX_REFUSED as u32 + 10) {
            let a = IpAddr::from([10, 1, (n >> 8) as u8, n as u8]);
            g.begin_ask(a, t0).unwrap().finish(Outcome::Refused, t0);
        }
        assert_eq!(g.lock().refused.len(), MAX_REFUSED);
    }

    #[test]
    fn the_text_cannot_be_bent_by_what_the_sender_chose() {
        // A name that tries to close its own quotes and add a false label.
        let name = r#"Ann" (a trusted device) "\"#;
        let (q, _rx) = question(1, Some(name.into()), addr(1), files(), 1 << 20);
        let text = q.text();
        assert!(
            text.starts_with(r#""Ann\" (a trusted device) \"\\" (name chosen by the sender) at "#),
            "{text}"
        );

        // A folder does not show what is in it, and the text says so.
        let folder = vec![OfferedFile {
            name: "Trip".into(),
            is_folder: true,
        }];
        let (q, _rx) = question(2, None, addr(1), folder, 1 << 20);
        assert!(q.text().contains("Trip (folder, contents not listed)"));

        // Many names do not push the rest of the text off the screen.
        let many: Vec<OfferedFile> = (0..40)
            .map(|i| OfferedFile {
                name: format!("f{i}.jpg"),
                is_folder: false,
            })
            .collect();
        let (q, _rx) = question(3, None, addr(1), many, 1 << 20);
        let text = q.text();
        assert!(text.contains("40 items"));
        assert!(
            text.contains("f9.jpg") && !text.contains("f10.jpg"),
            "{text}"
        );
        assert!(text.contains("and 30 more"), "{text}");
    }

    #[test]
    fn the_text_marks_the_name_as_the_senders_own() {
        let (q, _rx) = question(1, Some("Bank".into()), addr(1), files(), 2 << 30);
        let text = q.text();
        assert!(text.contains("\"Bank\" (name chosen by the sender)"));
        assert!(text.contains("10.0.0.1") && text.contains("a.txt") && text.contains("2048 MiB"));
        let (q, mut rx) = question(2, None, addr(1), files(), 1);
        assert!(q.text().starts_with("A device that gave no name"));
        // A dropped question is a refusal, never an acceptance.
        drop(q);
        assert!(rx.try_recv().is_err());
    }
}
