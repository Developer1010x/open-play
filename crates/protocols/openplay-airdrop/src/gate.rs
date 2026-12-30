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
pub struct Question {
    /// Names this question in [`crate::Event::Withdrawn`].
    pub id: u64,
    /// The name the sender gave itself, or `None` if it gave none. Nothing
    /// proves it: use [`Question::text`], or label it as the sender's claim.
    pub sender_name: Option<String>,
    /// The address the offer came from.
    pub address: IpAddr,
    /// What would be saved. Every name is one plain, checked file name.
    pub files: Vec<OfferedFile>,
    /// The most that would be received; an offer does not say its size.
    pub max_bytes: u64,
    answer: oneshot::Sender<bool>,
}

impl Question {
    /// The person allows this one transfer.
    pub fn accept(self) {
        let _ = self.answer.send(true);
    }

    /// The person refuses. The same address is then refused without a
    /// question for a while.
    pub fn refuse(self) {
        let _ = self.answer.send(false);
    }

    /// The question in words, with the name marked as the sender's own.
    pub fn text(&self) -> String {
        let who = match &self.sender_name {
            Some(name) => format!("\"{name}\" (name chosen by the sender)"),
            None => "A device that gave no name".to_string(),
        };
        let count = self.files.len();
        let names: Vec<String> = self
            .files
            .iter()
            .map(|f| {
                if f.is_folder {
                    format!("{} (folder)", f.name)
                } else {
                    f.name.clone()
                }
            })
            .collect();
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
    /// Nobody answered in time, or the question could not be shown.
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
    pub fn new(grant_time: Duration, cooldown: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: State::Free,
                refused: Vec::new(),
                next_id: 1,
            })),
            grant_time,
            cooldown,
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
        if !matches!(g.state, State::Free) {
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
}

impl AskTurn {
    /// Records how the question ended.
    pub fn finish(mut self, outcome: Outcome, now: Instant) {
        self.finished = true;
        let mut g = self.gate.lock();
        match outcome {
            Outcome::Accepted(files) => {
                g.state = State::Granted {
                    address: self.address,
                    files,
                    until: now + self.gate.grant_time,
                };
            }
            Outcome::Refused => {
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
            self.gate.lock().state = State::Free;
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
        Gate::new(Duration::from_secs(60), Duration::from_secs(30))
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
        assert!(g.begin_ask(addr(2), t0).is_ok());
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
    fn a_question_whose_connection_went_away_frees_the_gate() {
        let g = gate();
        let t0 = Instant::now();
        drop(g.begin_ask(addr(1), t0).unwrap());
        assert!(g.begin_upload(addr(1), t0).is_none());
        assert!(g.begin_ask(addr(2), t0).is_ok());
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
