//! What the endpoint knows: the clients, the receivers they may see, and the
//! one send that may be open. No socket and no disk here, and every function
//! that needs the time is given it, so the rules can be tested alone.
//!
//! The one way from [`Phase::Asked`] on is [`State::answer`], which only the
//! window calls, for a click.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openplay_abilities::input::{Cooldowns, Millis, COOLDOWN_BASE_MS};
use openplay_abilities::quick_send::{sanitize_file_name, Limits};
use openplay_abilities::Ability;
use openplay_crypto::pairing::random_hex;
use tokio::sync::mpsc;
use tracing::info;

use crate::message::{ClientMessage, FileItem, Reason, SendState, ServerMessage};
use crate::rate::Rate;
use crate::spool::SpooledFiles;
use crate::token::Token;

/// Most clients that have proved the token, at one time.
pub(crate) const MAX_CLIENTS: usize = 2;

/// Messages that may wait for a client which reads slowly. One more and it is
/// dropped. Enough for the longest list of receivers.
pub(crate) const OUT_QUEUE: usize = 256;

/// How often progress is told, at most.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// How often bytes that come in wake the window, at most.
const SHOWN_EVERY: Duration = Duration::from_millis(100);

/// Messages other than `data` accepted in a second, from all clients together:
/// a second connection is no second allowance. More is a flood.
const MESSAGES_PER_SECOND: u32 = 20;

/// Callers that proved the token and are let in, in a second.
const JOINS_PER_SECOND: u32 = 5;

/// How long a question must be seen before its buttons work. The window keeps
/// this time (the receiver's window has the same), so that a click meant for
/// what was there before does not answer. Here it tells a question that nobody can have answered.
pub const ANSWER_AFTER: Duration = Duration::from_millis(800);

/// The one name the refusals are counted under: they belong to the token, not
/// to a connection.
const TOKEN_HOLDER: &str = "local-send";

/// Names one send. Never used twice, also not after off and on, so an answer or a report meant for one
/// send cannot reach another.
pub type Ticket = u64;

/// Counts the tickets of every endpoint this process ever had.
static TICKETS: AtomicU64 = AtomicU64::new(1);

/// A receiver a client may be told about.
#[derive(Clone)]
pub struct Peer<P> {
    /// What tells receivers apart inside the app. Never given to a client.
    pub key: String,
    /// Its name, already cleaned.
    pub name: String,
    /// What the app needs to send to it. A send keeps the copy it was asked
    /// with, whatever the network says later.
    pub target: P,
}

/// A send waiting for a person's click.
#[derive(Clone)]
pub struct Question<P> {
    pub ticket: Ticket,
    /// The receiver as it was when the client asked.
    pub target: P,
    pub files: Arc<[FileItem]>,
    pub total: u64,
}

/// A send whose bytes are coming in from the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Incoming {
    pub ticket: Ticket,
    pub done: u64,
    pub total: u64,
}

/// A send a person allowed, with all its bytes here.
pub struct Arrived<P> {
    pub ticket: Ticket,
    pub target: P,
    pub files: SpooledFiles,
}

/// What the app tells about a send under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// The receiver has confirmed so many bytes.
    Progress(u64),
    Sent,
    Cancelled,
    Failed(Reason),
}

/// What a connection is told to do.
pub(crate) enum Command {
    /// The person pressed Send: take these files in.
    Begin {
        ticket: Ticket,
        id: u64,
        files: Arc<[FileItem]>,
    },
    /// That send is over: keep none of its bytes.
    Discard(Ticket),
}

pub(crate) type ClientId = u64;

/// A receiver as one client knows it.
struct Known {
    id: String,
    key: String,
    name: String,
    /// Told since the last `look on`.
    told: bool,
}

struct Client {
    out: mpsc::Sender<ServerMessage>,
    commands: mpsc::Sender<Command>,
    look: bool,
    known: Vec<Known>,
    /// The highest id it gave a send.
    last_id: Option<u64>,
}

enum Phase {
    Asked {
        since: Instant,
    },
    Incoming {
        done: u64,
        /// When the window was last woken for it.
        shown: Instant,
    },
    Arrived(SpooledFiles),
    /// The app has the files.
    Sending {
        told: Option<Instant>,
    },
}

/// Stops a session. Called with the state locked, so it must be quick and must
/// not call the endpoint.
pub(crate) type Stop = Box<dyn FnOnce() + Send>;

struct Active<P> {
    ticket: Ticket,
    client: ClientId,
    id: u64,
    target: P,
    files: Arc<[FileItem]>,
    total: u64,
    phase: Phase,
    /// Stops the app's session for it, once there is one.
    stop: Option<Stop>,
}

pub(crate) struct State<P> {
    pub(crate) token: Token,
    /// Goes up with each new token, so that a handshake begun with the old
    /// one cannot end in a client.
    pub(crate) epoch: u64,
    peers: Vec<Peer<P>>,
    clients: BTreeMap<ClientId, Client>,
    active: Option<Active<P>>,
    refused: Cooldowns,
    /// Questions the clients took back since a person last pressed Send.
    taken_back: u32,
    /// No new question before this: the last one was taken back.
    quiet_until: Option<Instant>,
    messages: Rate,
    joins: Rate,
    started: Instant,
    /// The last client's id.
    next: ClientId,
}

impl<P: Clone> State<P> {
    pub(crate) fn new(token: Token, now: Instant) -> Self {
        Self {
            token,
            epoch: 0,
            peers: Vec::new(),
            clients: BTreeMap::new(),
            active: None,
            refused: Cooldowns::default(),
            taken_back: 0,
            quiet_until: None,
            messages: Rate::new(MESSAGES_PER_SECOND, now),
            joins: Rate::new(JOINS_PER_SECOND, now),
            started: now,
            next: 0,
        }
    }

    fn millis(&self, now: Instant) -> Millis {
        let passed = now.saturating_duration_since(self.started).as_millis();
        Millis(u64::try_from(passed).unwrap_or(u64::MAX))
    }

    /// Every client and any open send goes. For a new token, and switching off.
    pub(crate) fn drop_everyone(&mut self) {
        self.epoch += 1;
        // Closes both channels of each, which ends its connection.
        self.clients.clear();
        if let Some(stop) = self.active.take().and_then(|active| active.stop) {
            stop();
        }
    }

    pub(crate) fn set_token(&mut self, token: Token) {
        self.drop_everyone();
        self.token = token;
        // The refusals were the old token's.
        self.refused = Cooldowns::default();
        self.taken_back = 0;
        self.quiet_until = None;
    }

    /// A caller proved the token of `epoch`. `None` if there is no room, if
    /// too many came in this second, or if the token was changed meanwhile.
    pub(crate) fn join(
        &mut self,
        epoch: u64,
        out: mpsc::Sender<ServerMessage>,
        commands: mpsc::Sender<Command>,
        now: Instant,
    ) -> Option<ClientId> {
        if epoch != self.epoch
            || self.joins.over(now).is_some()
            || self.clients.len() >= MAX_CLIENTS
        {
            return None;
        }
        self.next += 1;
        let id = self.next;
        self.clients.insert(
            id,
            Client {
                out,
                commands,
                look: false,
                known: Vec::new(),
                last_id: None,
            },
        );
        info!(clients = self.clients.len(), "A helper program connected");
        Some(id)
    }

    /// The client is gone, and what it asked for with it.
    pub(crate) fn leave(&mut self, client: ClientId, now: Instant) {
        if self.clients.remove(&client).is_some() {
            info!(
                clients = self.clients.len(),
                "A helper program disconnected"
            );
        }
        if self.active.as_ref().is_some_and(|a| a.client == client) {
            self.end_active(now);
        }
    }

    /// Ends the open send, whatever it was doing.
    fn end_active(&mut self, now: Instant) {
        let Some(active) = self.active.take() else {
            return;
        };
        if let Some(stop) = active.stop {
            stop();
        }
        if let Phase::Asked { since } = active.phase {
            // Otherwise a program could make a question come and go under the
            // pointer for ever, without once being refused. One that a person
            // had time to see, and once, is an honest change of mind.
            self.taken_back = self.taken_back.saturating_add(1);
            if self.taken_back > 1 || now.saturating_duration_since(since) < ANSWER_AFTER {
                let millis = self.millis(now);
                self.refused.record(TOKEN_HOLDER, Ability::Files, millis);
            } else {
                self.quiet_until = Some(now + Duration::from_millis(COOLDOWN_BASE_MS));
            }
        }
        if let Some(client) = self.clients.get(&active.client) {
            // Full means it is about to be dropped, with its bytes.
            let _ = client.commands.try_send(Command::Discard(active.ticket));
        }
    }

    /// Sends one message, and drops a client that does not read.
    fn push(&mut self, client: ClientId, message: ServerMessage, now: Instant) {
        let full = self
            .clients
            .get(&client)
            .is_some_and(|c| c.out.try_send(message).is_err());
        if full {
            self.leave(client, now);
        }
    }

    /// The end of the open send, told to its client.
    fn finish(&mut self, state: SendState, reason: Option<Reason>, now: Instant) {
        let Some(active) = &self.active else { return };
        let (client, id, total) = (active.client, active.id, active.total);
        let done = if state == SendState::Sent { total } else { 0 };
        info!(?state, ?reason, "A local send is over");
        self.end_active(now);
        let message = ServerMessage::Send {
            id,
            state,
            done,
            total,
            reason,
        };
        self.push(client, message, now);
    }

    fn active_mut(&mut self, ticket: Ticket) -> Option<&mut Active<P>> {
        self.active.as_mut().filter(|a| a.ticket == ticket)
    }

    // ── From a client ───────────────────────────────────────────────────

    /// One message other than `data`. `false` if the client must be dropped.
    pub(crate) fn hear(&mut self, client: ClientId, message: ClientMessage, now: Instant) -> bool {
        if self.messages.over(now).is_some() {
            return false;
        }
        match message {
            ClientMessage::Look { on } => self.look(client, on, now),
            ClientMessage::Send { id, peer, files } => {
                return self.ask(client, id, &peer, files, now);
            }
            ClientMessage::Cancel { id } => self.cancel(client, id, now),
            ClientMessage::Data { .. } => return false,
        }
        true
    }

    pub(crate) fn look(&mut self, client: ClientId, on: bool, now: Instant) {
        let Some(slot) = self.clients.get_mut(&client) else {
            return;
        };
        slot.look = on;
        for known in &mut slot.known {
            known.told = false;
        }
        self.tell_peers(client, now);
    }

    /// Brings one client's list up to date. Ids stay with a receiver for as
    /// long as it is there; names are told only while the client looks.
    fn tell_peers(&mut self, client: ClientId, now: Instant) {
        let Some(slot) = self.clients.get_mut(&client) else {
            return;
        };
        let (peers, look) = (&self.peers, slot.look);
        let mut news = Vec::new();
        slot.known.retain(|known| {
            let here = peers.iter().any(|p| p.key == known.key);
            if !here && known.told {
                news.push(ServerMessage::PeerGone {
                    id: known.id.clone(),
                });
            }
            here
        });
        if look {
            for peer in peers {
                let at = match slot.known.iter().position(|k| k.key == peer.key) {
                    Some(at) => at,
                    None => {
                        slot.known.push(Known {
                            id: random_hex(),
                            key: peer.key.clone(),
                            name: String::new(),
                            told: false,
                        });
                        slot.known.len() - 1
                    }
                };
                let known = &mut slot.known[at];
                if !known.told || known.name != peer.name {
                    known.told = true;
                    known.name.clone_from(&peer.name);
                    news.push(ServerMessage::Peer {
                        id: known.id.clone(),
                        name: peer.name.clone(),
                    });
                }
            }
        }
        for message in news {
            self.push(client, message, now);
        }
    }

    /// A client asks to send. Returns `false` if it broke the protocol and
    /// must be dropped. Each id must be higher than those before, so that none
    /// is used twice: late bytes of an old send could not be told from bytes
    /// that come before the new one was allowed.
    pub(crate) fn ask(
        &mut self,
        client: ClientId,
        id: u64,
        peer: &str,
        files: Vec<FileItem>,
        now: Instant,
    ) -> bool {
        let Some(slot) = self.clients.get_mut(&client) else {
            return false;
        };
        if slot.last_id.is_some_and(|last| id <= last) {
            return false;
        }
        slot.last_id = Some(id);
        let total = files.iter().fold(0u64, |t, f| t.saturating_add(f.size));
        match self.may_ask(client, peer, &files, total, now) {
            Ok(target) => {
                let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
                info!(
                    files = files.len(),
                    bytes = total,
                    "A helper program asks to send files"
                );
                self.active = Some(Active {
                    ticket,
                    client,
                    id,
                    target,
                    files: files.into(),
                    total,
                    phase: Phase::Asked { since: now },
                    stop: None,
                });
            }
            Err(reason) => {
                info!(?reason, "A local send was refused without a question");
                let message = ServerMessage::Send {
                    id,
                    state: SendState::Failed,
                    done: 0,
                    total,
                    reason: Some(reason),
                };
                self.push(client, message, now);
            }
        }
        true
    }

    /// The receiver to ask about, or why nobody is asked.
    fn may_ask(
        &self,
        client: ClientId,
        peer: &str,
        files: &[FileItem],
        total: u64,
        now: Instant,
    ) -> Result<P, Reason> {
        let limits = Limits::default();
        if files.is_empty() {
            return Err(Reason::NoFiles);
        }
        if files.len() > limits.max_files {
            return Err(Reason::TooManyFiles);
        }
        // `total` stops at the largest number instead of starting over.
        if total > limits.max_total_bytes {
            return Err(Reason::TooBig);
        }
        // A name that would have to be changed is refused, as the receiver does.
        let plain = |f: &FileItem| sanitize_file_name(&f.name).is_ok_and(|clean| clean == f.name);
        if !files.iter().all(plain) {
            return Err(Reason::BadName);
        }
        if self.active.is_some() {
            return Err(Reason::Busy);
        }
        let waits = self
            .refused
            .remaining(TOKEN_HOLDER, Ability::Files, self.millis(now))
            .is_some();
        if waits || self.quiet_until.is_some_and(|until| now < until) {
            return Err(Reason::Wait);
        }
        let known = self
            .clients
            .get(&client)
            .and_then(|c| c.known.iter().find(|k| k.id == peer));
        known
            .and_then(|k| self.peers.iter().find(|p| p.key == k.key))
            .map(|p| p.target.clone())
            .ok_or(Reason::NoPeer)
    }

    /// Only the client that asked can take a send back, by its own id for it.
    pub(crate) fn cancel(&mut self, client: ClientId, id: u64, now: Instant) {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.client == client && a.id == id)
        {
            self.finish(SendState::Cancelled, None, now);
        }
    }

    /// The connection is about to take the bytes in. `false` if the send is
    /// over already.
    pub(crate) fn ready(&mut self, ticket: Ticket, now: Instant) -> bool {
        let Some((client, id)) = self.active_mut(ticket).map(|a| (a.client, a.id)) else {
            return false;
        };
        self.push(client, ServerMessage::Ready { id }, now);
        true
    }

    /// Counts bytes in. Returns whether it is time to show it.
    pub(crate) fn received(&mut self, ticket: Ticket, bytes: u64, now: Instant) -> bool {
        let Some(Phase::Incoming { done, shown }) = self.active_mut(ticket).map(|a| &mut a.phase)
        else {
            return false;
        };
        *done += bytes;
        let due = now.saturating_duration_since(*shown) >= SHOWN_EVERY;
        if due {
            *shown = now;
        }
        due
    }

    /// All bytes are here. Dropped, and so deleted, if the send is over.
    pub(crate) fn arrived(&mut self, ticket: Ticket, files: SpooledFiles, now: Instant) {
        let Some(active) = self.active_mut(ticket) else {
            return;
        };
        if !matches!(active.phase, Phase::Incoming { .. }) {
            return;
        }
        active.phase = Phase::Arrived(files);
        self.tell_progress(0, now);
    }

    pub(crate) fn fail(&mut self, ticket: Ticket, reason: Reason, now: Instant) {
        if self.active_mut(ticket).is_some() {
            self.finish(SendState::Failed, Some(reason), now);
        }
    }

    // ── From the window ─────────────────────────────────────────────────

    pub(crate) fn set_peers(&mut self, peers: Vec<Peer<P>>, now: Instant) {
        self.peers = peers;
        let clients: Vec<ClientId> = self.clients.keys().copied().collect();
        for client in clients {
            self.tell_peers(client, now);
        }
    }

    pub(crate) fn question(&self) -> Option<Question<P>> {
        let active = self.active.as_ref()?;
        matches!(active.phase, Phase::Asked { .. }).then(|| Question {
            ticket: active.ticket,
            target: active.target.clone(),
            files: active.files.clone(),
            total: active.total,
        })
    }

    pub(crate) fn answer(&mut self, ticket: Ticket, send: bool, now: Instant) {
        let millis = self.millis(now);
        let Some(active) = self.active_mut(ticket) else {
            return;
        };
        if !matches!(active.phase, Phase::Asked { .. }) {
            return;
        }
        // Answered: this question was not taken back.
        active.phase = Phase::Incoming {
            done: 0,
            shown: now,
        };
        if !send {
            self.refused.record(TOKEN_HOLDER, Ability::Files, millis);
            self.finish(SendState::Declined, None, now);
            return;
        }
        let (client, begin) = (
            active.client,
            Command::Begin {
                ticket,
                id: active.id,
                files: active.files.clone(),
            },
        );
        info!("A person allowed a local send");
        self.taken_back = 0;
        let told = self
            .clients
            .get(&client)
            .is_some_and(|c| c.commands.try_send(begin).is_ok());
        if !told {
            self.leave(client, now);
        }
    }

    pub(crate) fn incoming(&self) -> Option<Incoming> {
        let active = self.active.as_ref()?;
        match active.phase {
            Phase::Incoming { done, .. } => Some(Incoming {
                ticket: active.ticket,
                done,
                total: active.total,
            }),
            _ => None,
        }
    }

    pub(crate) fn take_arrived(&mut self) -> Option<Arrived<P>> {
        let active = self.active.as_mut()?;
        if !matches!(active.phase, Phase::Arrived(_)) {
            return None;
        }
        let phase = std::mem::replace(&mut active.phase, Phase::Sending { told: None });
        let Phase::Arrived(files) = phase else {
            return None;
        };
        Some(Arrived {
            ticket: active.ticket,
            target: active.target.clone(),
            files,
        })
    }

    /// How to stop the session for a send, which is done at once if the send
    /// is over already.
    pub(crate) fn stop_with(&mut self, ticket: Ticket, stop: Stop) {
        match self.active_mut(ticket) {
            Some(active) => active.stop = Some(stop),
            None => stop(),
        }
    }

    pub(crate) fn is_wanted(&self, ticket: Ticket) -> bool {
        self.active.as_ref().is_some_and(|a| a.ticket == ticket)
    }

    pub(crate) fn report(&mut self, ticket: Ticket, report: Report, now: Instant) {
        let Some(active) = self.active_mut(ticket) else {
            return;
        };
        if !matches!(report, Report::Progress(_)) {
            // The app says itself that the session is over.
            active.stop = None;
        }
        match report {
            Report::Progress(done) => self.tell_progress(done, now),
            Report::Sent => self.finish(SendState::Sent, None, now),
            Report::Cancelled => self.finish(SendState::Cancelled, None, now),
            Report::Failed(reason) => self.finish(SendState::Failed, Some(reason), now),
        }
    }

    fn tell_progress(&mut self, done: u64, now: Instant) {
        let Some(active) = &mut self.active else {
            return;
        };
        if let Phase::Sending { told } = &mut active.phase {
            if told.is_some_and(|at| now.saturating_duration_since(at) < PROGRESS_EVERY) {
                return;
            }
            *told = Some(now);
        }
        let message = ServerMessage::Send {
            id: active.id,
            state: SendState::Sending,
            done: done.min(active.total),
            total: active.total,
            reason: None,
        };
        let client = active.client;
        self.push(client, message, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        state: State<&'static str>,
        now: Instant,
        /// The last id used by `refused`.
        id: u64,
    }

    /// One client's end of its two channels.
    struct Side {
        client: ClientId,
        out: mpsc::Receiver<ServerMessage>,
        commands: mpsc::Receiver<Command>,
    }

    impl Side {
        fn next(&mut self) -> Option<ServerMessage> {
            self.out.try_recv().ok()
        }

        fn peer(&mut self) -> String {
            match self.next() {
                Some(ServerMessage::Peer { id, .. }) => id,
                other => panic!("no peer but {other:?}"),
            }
        }

        fn ended(&mut self) -> (SendState, Option<Reason>) {
            match self.next() {
                Some(ServerMessage::Send { state, reason, .. }) => (state, reason),
                other => panic!("no state but {other:?}"),
            }
        }
    }

    fn peer(key: &str, name: &str, target: &'static str) -> Peer<&'static str> {
        Peer {
            key: key.into(),
            name: name.into(),
            target,
        }
    }

    fn file(name: &str, size: u64) -> FileItem {
        FileItem {
            name: name.into(),
            size,
        }
    }

    fn rig() -> Rig {
        let now = Instant::now();
        let mut state = State::new(Token::generate(), now);
        state.set_peers(vec![peer("key-1", "Board", "first")], now);
        Rig { state, now, id: 0 }
    }

    impl Rig {
        fn join(&mut self) -> Side {
            let (out_tx, out) = mpsc::channel(OUT_QUEUE);
            let (tx, commands) = mpsc::channel(8);
            let client = self
                .state
                .join(self.state.epoch, out_tx, tx, self.now)
                .unwrap();
            Side {
                client,
                out,
                commands,
            }
        }

        fn looking(&mut self) -> (Side, String) {
            let mut side = self.join();
            self.state.look(side.client, true, self.now);
            let id = side.peer();
            (side, id)
        }

        fn ask(&mut self, side: &Side, id: u64, peer: &str) -> bool {
            self.state
                .ask(side.client, id, peer, vec![file("a.txt", 3)], self.now)
        }

        fn refused(&mut self, side: &mut Side, files: Vec<FileItem>, peer: &str) -> Reason {
            self.id += 1;
            assert!(self.state.ask(side.client, self.id, peer, files, self.now));
            assert!(self.state.question().is_none(), "nobody may be asked");
            let (state, reason) = side.ended();
            assert_eq!(state, SendState::Failed);
            reason.unwrap()
        }

        fn wait(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
        }
    }

    #[test]
    fn receivers_are_told_only_while_looking_and_under_ids_of_the_connection() {
        let mut rig = rig();
        let mut quiet = rig.join();
        rig.state
            .set_peers(vec![peer("key-1", "Board", "first")], rig.now);
        assert!(quiet.next().is_none(), "not looking, not told");

        let (mut a, first) = rig.looking();
        rig.state.leave(quiet.client, rig.now);
        let (mut b, second) = rig.looking();
        assert_ne!(first, second, "two connections must not share an id");
        assert!(!first.contains("key-1") && first.len() == 64);

        // The same list again says nothing; a new name and a loss do.
        rig.state
            .set_peers(vec![peer("key-1", "Board", "first")], rig.now);
        assert!(a.next().is_none());
        rig.state
            .set_peers(vec![peer("key-1", "Hall", "first")], rig.now);
        assert_eq!(a.peer(), first);
        rig.state.look(b.client, false, rig.now);
        b.peer();
        rig.state.set_peers(vec![], rig.now);
        assert!(matches!(a.next(), Some(ServerMessage::PeerGone { id }) if id == first));
        assert!(b.next().is_none(), "stopped looking");
    }

    #[test]
    fn hostile_lists_are_refused_and_nobody_is_asked() {
        let mut rig = rig();
        let (mut side, peer) = rig.looking();
        for name in [
            "",
            ".",
            "..",
            "../a",
            "/etc/passwd",
            "a/b",
            "a\\b",
            "C:\\a",
            "\\\\host\\share",
            "a\0b",
            "a\nb",
            "a\u{202E}gpj.exe",
            "a\u{200B}b",
            "CON",
            "con.txt",
            "a.txt.",
            "a.txt ",
            " a.txt",
            &"a".repeat(201),
        ] {
            let files = vec![file("fine.txt", 1), file(name, 1)];
            assert_eq!(
                rig.refused(&mut side, files, &peer),
                Reason::BadName,
                "{name:?}"
            );
        }
        let gib = 1024 * 1024 * 1024;
        assert_eq!(rig.refused(&mut side, vec![], &peer), Reason::NoFiles);
        assert_eq!(
            rig.refused(&mut side, vec![file("a", 1); 101], &peer),
            Reason::TooManyFiles
        );
        assert_eq!(
            rig.refused(&mut side, vec![file("a", 2 * gib), file("b", 1)], &peer),
            Reason::TooBig
        );
        // A sum past the largest number does not start again from zero.
        assert_eq!(
            rig.refused(&mut side, vec![file("a", u64::MAX), file("b", 2)], &peer),
            Reason::TooBig
        );
        assert_eq!(
            rig.refused(&mut side, vec![file("a", 1)], "key-1"),
            Reason::NoPeer
        );
        // The most that is allowed is asked about.
        let most = vec![file("a", 1); 100];
        assert!(rig.state.ask(side.client, 100, &peer, most, rig.now));
        assert_eq!(rig.state.question().unwrap().total, 100);
    }

    #[test]
    fn an_id_of_another_connection_names_nothing() {
        let mut rig = rig();
        let (_a, theirs) = rig.looking();
        let (mut b, _) = rig.looking();
        let files = vec![file("a", 1)];
        assert_eq!(rig.refused(&mut b, files, &theirs), Reason::NoPeer);
    }

    #[test]
    fn the_question_keeps_the_receiver_it_was_asked_with() {
        let mut rig = rig();
        let (mut side, peer_id) = rig.looking();
        assert!(rig.ask(&side, 1, &peer_id));
        // Somebody on the network takes over the name.
        rig.state
            .set_peers(vec![peer("key-1", "Board", "other")], rig.now);
        let question = rig.state.question().unwrap();
        assert_eq!(question.target, "first");
        rig.state.answer(question.ticket, true, rig.now);
        assert!(matches!(
            side.commands.try_recv(),
            Ok(Command::Begin { id: 1, .. })
        ));
        assert!(rig.state.ready(question.ticket, rig.now));
        assert!(matches!(side.next(), Some(ServerMessage::Ready { id: 1 })));
        let root = tempfile::tempdir().unwrap();
        let spool = crate::spool::Spool::create(root.path(), 7295).unwrap();
        rig.state
            .arrived(question.ticket, SpooledFiles::new(spool, vec![]), rig.now);
        assert_eq!(rig.state.take_arrived().unwrap().target, "first");
        assert!(rig.state.take_arrived().is_none());
    }

    #[test]
    fn one_at_a_time_and_a_stranger_cannot_cancel_or_answer() {
        let mut rig = rig();
        let (mut a, peer_a) = rig.looking();
        let (mut b, peer_b) = rig.looking();
        assert!(rig.ask(&a, 7, &peer_a));
        let ticket = rig.state.question().unwrap().ticket;
        assert!(rig.ask(&b, 7, &peer_b));
        assert_eq!(b.ended(), (SendState::Failed, Some(Reason::Busy)));

        // The same number, but it is not b's send.
        rig.state.cancel(b.client, 7, rig.now);
        rig.state.cancel(a.client, 8, rig.now);
        rig.state.answer(ticket + 1, true, rig.now);
        rig.state
            .report(ticket + 1, Report::Failed(Reason::NotSent), rig.now);
        assert_eq!(rig.state.question().unwrap().ticket, ticket);
        assert!(a.next().is_none() && b.next().is_none());

        // An id used before is a broken client.
        assert!(!rig.ask(&a, 7, &peer_a));

        rig.state.cancel(a.client, 7, rig.now);
        assert!(rig.state.question().is_none());
        assert_eq!(a.ended(), (SendState::Cancelled, None));
    }

    #[test]
    fn a_refusal_makes_the_token_wait_and_reconnecting_does_not_help() {
        let mut rig = rig();
        let mut wait = COOLDOWN_BASE_MS;
        for _ in 0..12 {
            let (mut side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            let ticket = rig.state.question().unwrap().ticket;
            rig.state.answer(ticket, false, rig.now);
            assert_eq!(side.ended(), (SendState::Declined, None));
            rig.state.leave(side.client, rig.now);

            // A new connection just before the wait is over is refused.
            rig.wait(wait - 1);
            let (mut side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            assert_eq!(side.ended(), (SendState::Failed, Some(Reason::Wait)));
            rig.state.leave(side.client, rig.now);
            rig.wait(1);
            wait = (wait * 2).min(60 * 60 * 1000);
        }
        assert_eq!(wait, 60 * 60 * 1000);

        // A new token starts with a clean sheet.
        let (side, peer) = rig.looking();
        assert!(rig.ask(&side, 1, &peer));
        let ticket = rig.state.question().unwrap().ticket;
        rig.state.answer(ticket, false, rig.now);
        rig.state.set_token(Token::generate());
        let (side, peer) = rig.looking();
        assert!(rig.ask(&side, 1, &peer));
        assert!(rig.state.question().is_some());
    }

    #[test]
    fn a_question_taken_back_cannot_come_again_at_once() {
        let mut rig = rig();
        let (side, peer) = rig.looking();
        assert!(rig.ask(&side, 1, &peer));
        rig.state.leave(side.client, rig.now);
        assert!(rig.state.question().is_none(), "nobody asks any more");

        let (mut side, peer) = rig.looking();
        assert!(rig.ask(&side, 1, &peer));
        assert_eq!(side.ended(), (SendState::Failed, Some(Reason::Wait)));
        rig.wait(COOLDOWN_BASE_MS);
        assert!(rig.ask(&side, 2, &peer));
        assert!(rig.state.question().is_some());
    }

    /// The time until a new connection is asked about again.
    fn waited(rig: &mut Rig) -> u64 {
        let mut ms = 0;
        loop {
            let (mut side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            if rig.state.question().is_some() {
                // The one that got through is taken back by the caller.
                rig.wait(1000);
                rig.state.leave(side.client, rig.now);
                return ms;
            }
            assert_eq!(side.ended(), (SendState::Failed, Some(Reason::Wait)));
            rig.state.leave(side.client, rig.now);
            rig.wait(1000);
            ms += 1000;
        }
    }

    #[test]
    fn taking_questions_back_again_and_again_makes_the_wait_longer() {
        // One cancel after a look at it costs five seconds, and the second
        // begins the row that doubles.
        let mut rig = rig();
        assert_eq!(waited(&mut rig), 0);
        for expected in [5, 5, 10, 20, 40, 80] {
            assert_eq!(waited(&mut rig), expected * 1000);
        }
    }

    #[test]
    fn a_question_gone_before_it_could_be_answered_counts_as_a_refusal() {
        let mut rig = rig();
        for expected in [0, 5, 10, 20] {
            let (mut side, peer) = rig.looking();
            if expected > 0 {
                rig.wait(expected * 1000 - 1);
                assert!(rig.ask(&side, 1, &peer));
                assert_eq!(side.ended(), (SendState::Failed, Some(Reason::Wait)));
                rig.wait(1);
            }
            assert!(rig.ask(&side, 2, &peer));
            assert!(rig.state.question().is_some(), "after {expected} s");
            rig.wait(799);
            rig.state.leave(side.client, rig.now);
        }
    }

    #[test]
    fn a_send_that_was_allowed_ends_the_row_of_questions_taken_back() {
        let mut rig = rig();
        for _ in 0..4 {
            rig.wait(COOLDOWN_BASE_MS);
            let (mut side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            rig.wait(1000);
            rig.state.cancel(side.client, 1, rig.now);
            assert_eq!(side.ended(), (SendState::Cancelled, None));
            rig.wait(COOLDOWN_BASE_MS);
            assert!(rig.ask(&side, 2, &peer));
            let ticket = rig.state.question().expect("one honest cancel").ticket;
            rig.state.answer(ticket, true, rig.now);
            rig.state.leave(side.client, rig.now);
        }
    }

    /// Off and on again is another state. The window tells questions apart by
    /// their ticket, and must not take a new one for one it has seen.
    #[test]
    fn two_endpoints_never_share_a_ticket() {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..3 {
            let mut rig = rig();
            let (side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            let ticket = rig.state.question().unwrap().ticket;
            assert!(seen.insert(ticket), "{ticket} was used before");
        }
    }

    #[test]
    fn the_session_is_stopped_once_whoever_ends_the_send_but_the_app() {
        use std::sync::atomic::AtomicUsize;
        type End = fn(&mut Rig, &Side, Ticket);
        let ends: [(End, usize); 6] = [
            (|rig, side, _| rig.state.cancel(side.client, 1, rig.now), 1),
            (|rig, side, _| rig.state.leave(side.client, rig.now), 1),
            (|rig, _, _| rig.state.drop_everyone(), 1),
            (|rig, _, _| rig.state.set_token(Token::generate()), 1),
            (|rig, _, t| rig.state.report(t, Report::Sent, rig.now), 0),
            (
                |rig, _, t| rig.state.report(t, Report::Progress(1), rig.now),
                0,
            ),
        ];
        for (at, (end, expected)) in ends.into_iter().enumerate() {
            let mut rig = rig();
            let (side, peer) = rig.looking();
            assert!(rig.ask(&side, 1, &peer));
            let ticket = rig.state.question().unwrap().ticket;
            rig.state.answer(ticket, true, rig.now);
            let stopped = Arc::new(AtomicUsize::new(0));
            let stop = |count: &Arc<AtomicUsize>| -> Stop {
                let count = Arc::clone(count);
                Box::new(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                })
            };
            rig.state.stop_with(ticket, stop(&stopped));
            end(&mut rig, &side, ticket);
            assert_eq!(stopped.load(Ordering::Relaxed), expected, "end {at}");
            // Told too late: it is stopped right then.
            if expected == 1 {
                rig.state.stop_with(ticket, stop(&stopped));
                assert_eq!(stopped.load(Ordering::Relaxed), 2);
            }
        }
    }

    #[test]
    fn coming_and_going_is_limited_for_the_token() {
        let mut rig = rig();
        let come_and_go = |rig: &mut Rig| {
            let (out, _keep) = mpsc::channel(1);
            let (commands, _keep) = mpsc::channel(1);
            let client = rig.state.join(rig.state.epoch, out, commands, rig.now);
            client.map(|client| rig.state.leave(client, rig.now))
        };
        for _ in 0..JOINS_PER_SECOND {
            assert!(come_and_go(&mut rig).is_some());
        }
        rig.wait(999);
        assert!(come_and_go(&mut rig).is_none());
        rig.wait(1);
        assert!(come_and_go(&mut rig).is_some());
    }

    #[test]
    fn a_new_token_and_switching_off_drop_every_client_and_the_question() {
        let mut rig = rig();
        let epoch = rig.state.epoch;
        let (mut a, peer) = rig.looking();
        let mut b = rig.join();
        assert!(rig.ask(&a, 1, &peer));
        let old = rig.state.question().unwrap().ticket;
        rig.state.set_token(Token::generate());
        assert!(rig.state.question().is_none() && !rig.state.is_wanted(old));
        assert!(a.out.blocking_recv().is_none() && a.commands.blocking_recv().is_none());
        assert!(b.commands.blocking_recv().is_none());
        // A handshake begun with the old token ends in nothing.
        let (out, _keep) = mpsc::channel(1);
        let (commands, _keep) = mpsc::channel(1);
        assert!(rig.state.join(epoch, out, commands, rig.now).is_none());
    }

    #[test]
    fn there_is_room_for_two_clients_and_a_deaf_one_is_dropped() {
        let mut rig = rig();
        let (side, peer) = rig.looking();
        let _second = rig.join();
        let (out, _keep) = mpsc::channel(1);
        let (commands, _keep) = mpsc::channel(1);
        assert!(rig
            .state
            .join(rig.state.epoch, out, commands, rig.now)
            .is_none());

        assert!(rig.ask(&side, 1, &peer));
        for _ in 0..=OUT_QUEUE {
            rig.state.look(side.client, true, rig.now);
        }
        assert!(rig.state.clients.len() == 1);
        assert!(rig.state.question().is_none(), "its question went with it");
    }

    #[test]
    fn progress_is_told_now_and_then_and_the_end_always() {
        let mut rig = rig();
        let (mut side, peer) = rig.looking();
        assert!(rig.ask(&side, 1, &peer));
        let ticket = rig.state.question().unwrap().ticket;
        rig.state.answer(ticket, true, rig.now);
        assert_eq!(rig.state.incoming().unwrap().total, 3);
        assert!(!rig.state.received(ticket, 1, rig.now), "just shown");
        rig.wait(100);
        assert!(rig.state.received(ticket, 1, rig.now));
        assert_eq!(rig.state.incoming().unwrap().done, 2);
        let root = tempfile::tempdir().unwrap();
        let spool = crate::spool::Spool::create(root.path(), 7295).unwrap();
        rig.state
            .arrived(ticket, SpooledFiles::new(spool, vec![]), rig.now);
        assert_eq!(side.ended(), (SendState::Sending, None));
        let _files = rig.state.take_arrived().unwrap();
        for done in 0..50 {
            rig.state.report(ticket, Report::Progress(done), rig.now);
        }
        assert_eq!(side.ended(), (SendState::Sending, None));
        assert!(side.next().is_none());
        rig.state.report(ticket, Report::Sent, rig.now);
        assert!(matches!(
            side.next(),
            Some(ServerMessage::Send {
                state: SendState::Sent,
                done: 3,
                total: 3,
                ..
            })
        ));
        assert!(!rig.state.is_wanted(ticket));
    }
}
