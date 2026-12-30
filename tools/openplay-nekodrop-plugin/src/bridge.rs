//! The bridge itself: one thread that hears NekoDrop and OpenPlay, and turns
//! what one says into what the other understands.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use openplay_abilities::quick_send::Limits;
use openplay_local_send::client::{self, ClientReader, ClientWriter, ConnectError};
use openplay_local_send::{
    ClientMessage, FileItem, Reason, SendState, ServerMessage, Token, DEFAULT_LOCAL_SEND_PORT,
    MAX_CONTROL_LINE,
};
use serde_json::{Map, Value};

use crate::files::{self, Outgoing, Pumped, Refused};
use crate::host::{Events, HostLine, SendId};
use crate::log;

/// The wait before the first new try to reach OpenPlay, and the longest one.
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(30);

// What the user of NekoDrop is told when a send fails. No name, no address.
const NO_TOKEN: &str =
    "Put the token from OpenPlay in this plugin's settings (OpenPlay: Settings, Quick Send from other programs, Copy)";
const NOT_RUNNING: &str =
    "OpenPlay does not answer. Start OpenPlay on this PC and switch on \"Quick Send from other programs\" in its settings";
const WRONG_TOKEN: &str = "The token in this plugin's settings is not the one OpenPlay shows now";
const ONE_AT_A_TIME: &str = "One send at a time: wait until the one before is over";
const SAME_ID: &str = "NekoDrop used twice the id of a send that was not over; it was stopped";
const CLOSED: &str = "OpenPlay closed the connection";
const BAD_REQUEST: &str = "The request for this send could not be read";
const NOT_A_FILE: &str = "Only files can be sent, no folders and no links";
const ELSEWHERE: &str = "Only a file on a drive of this PC can be sent";
const UNREADABLE: &str = "A file could not be read";
const BAD_NAME: &str = "OpenPlay does not take a file with such a name";
const TOO_MANY: &str = "Too many files for one send (100 at most)";
const TOO_BIG: &str = "The files are too big for one send (2 GB at most together)";

/// Most receivers shown in NekoDrop at a time. Further ones are left out
/// until one of those goes.
const MAX_PEERS: usize = 64;

/// The longest id of a receiver that is passed on, in bytes. OpenPlay's are
/// shorter.
const MAX_PEER_ID: usize = 128;

/// Most characters of a receiver's name that NekoDrop is given.
const MAX_NAME_CHARS: usize = 64;

/// A receiver's name as NekoDrop gets it: no control character, and not long.
/// OpenPlay cleans names too; this does not rely on it.
fn shown_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect()
}

/// The lowest port taken from the settings, as in `plugin.json`.
const LOWEST_PORT: u16 = 1024;

/// What the bridge thread waits for.
pub enum Event {
    Host(HostLine),
    /// NekoDrop closed the plugin's stdin.
    HostGone,
    /// From the connection with this number.
    Server(u64, ServerMessage),
    Closed(u64),
    /// A file of this send (OpenPlay's id) could not be read to its end.
    FileFailed(u64, u64),
}

/// A send NekoDrop asked for and OpenPlay has not ended.
struct Open {
    host: SendId,
    /// The id it has on the connection with OpenPlay.
    id: u64,
    /// Open until OpenPlay's user pressed Send; then the pump has them.
    files: Option<Vec<Outgoing>>,
    /// Tells the pump to stop.
    stop: Arc<AtomicBool>,
    /// OpenPlay was asked to take it back. It is asked once.
    cancelled: bool,
}

struct Connection {
    writer: Arc<ClientWriter>,
    number: u64,
    /// The id of the next send. OpenPlay wants each higher than the last.
    next_id: u64,
}

pub struct Bridge<W> {
    events: Events<W>,
    /// For the threads this one starts.
    back: SyncSender<Event>,
    token: Option<Token>,
    port: u16,
    look: bool,
    connection: Option<Connection>,
    /// Counts the connections, so that news of an old one is not taken for
    /// news of this one.
    connections: u64,
    /// The receivers NekoDrop was told about, by OpenPlay's id.
    peers: Vec<String>,
    /// One at most.
    sends: Vec<Open>,
    retry_at: Instant,
    retry_after: Duration,
    /// Why the last try to reach OpenPlay failed.
    refused: &'static str,
}

impl<W: Write> Bridge<W> {
    pub fn new(out: W, back: SyncSender<Event>) -> Self {
        Self {
            events: Events::new(out),
            back,
            token: None,
            port: DEFAULT_LOCAL_SEND_PORT,
            look: false,
            connection: None,
            connections: 0,
            peers: Vec::new(),
            sends: Vec::new(),
            retry_at: Instant::now(),
            retry_after: FIRST_RETRY,
            refused: NOT_RUNNING,
        }
    }

    /// Runs until NekoDrop says `quit` or goes away.
    pub fn run(mut self, inbox: &Receiver<Event>) {
        while !self.events.closed {
            let event = if self.look && self.connection.is_none() {
                let wait = self.retry_at.saturating_duration_since(Instant::now());
                match inbox.recv_timeout(wait) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => {
                        self.reach();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match inbox.recv() {
                    Ok(event) => event,
                    Err(_) => break,
                }
            };
            match event {
                Event::Host(HostLine::Quit) | Event::HostGone => break,
                Event::Host(line) => self.host(line),
                Event::Server(number, message) if self.is_current(number) => self.server(message),
                Event::Closed(number) if self.is_current(number) => self.lost(),
                Event::FileFailed(number, id) if self.is_current(number) => {
                    self.stop(id, UNREADABLE)
                }
                // News of a connection that is over.
                Event::Server(..) | Event::Closed(_) | Event::FileFailed(..) => {}
            }
        }
        // Closing the connection takes back whatever was open.
        self.hang_up();
    }

    fn is_current(&self, number: u64) -> bool {
        matches!(&self.connection, Some(c) if c.number == number)
    }

    fn host(&mut self, line: HostLine) {
        match line {
            HostLine::Config { values } => self.config(&values),
            HostLine::Look { on } if on != self.look => {
                self.look = on;
                if self.connection.is_none() {
                    if on {
                        self.reach();
                    }
                } else {
                    self.say(|writer| writer.look(on));
                }
            }
            HostLine::Send { id, peer, files } => self.send(id, &peer, &files),
            HostLine::Cancel { id } => {
                let open = self.sends.iter_mut().find(|open| open.host == id);
                if let Some(open) = open.filter(|open| !open.cancelled) {
                    // OpenPlay answers with `cancelled`, which ends it here.
                    open.cancelled = true;
                    open.stop.store(true, Ordering::Relaxed);
                    let id = open.id;
                    self.say(|writer| writer.cancel(id));
                }
            }
            HostLine::Look { .. } | HostLine::Quit | HostLine::Other => {}
        }
    }

    /// The settings. NekoDrop sends them first, and restarts the plugin when
    /// they change; should they come again, the connection is made anew.
    fn config(&mut self, values: &Map<String, Value>) {
        let token = values
            .get("token")
            .and_then(Value::as_str)
            .and_then(|text| Token::parse(text.trim()));
        if token.is_none() {
            log("No token in the settings, or not one of OpenPlay's");
        }
        let port = port_in(values);
        if port.is_none() && values.contains_key("port") {
            log("The port in the settings is not a port; the usual one is used");
        }
        self.token = token;
        self.port = port.unwrap_or(DEFAULT_LOCAL_SEND_PORT);
        if self.connection.is_some() {
            self.lost();
        }
        self.retry_after = FIRST_RETRY;
        self.retry_at = Instant::now();
    }

    /// Tries to connect to OpenPlay, and says when to try next if it fails.
    fn reach(&mut self) -> Option<&'static str> {
        let refused = match self.connect() {
            Ok(()) => {
                self.retry_after = FIRST_RETRY;
                return None;
            }
            Err(refused) => refused,
        };
        self.retry_at = Instant::now() + self.retry_after;
        self.retry_after = (self.retry_after * 2).min(LONGEST_RETRY);
        self.refused = refused;
        Some(refused)
    }

    fn connect(&mut self) -> Result<(), &'static str> {
        let token = self.token.as_ref().ok_or(NO_TOKEN)?;
        // To 127.0.0.1 and nowhere else: the client has no other address.
        let (writer, reader) = client::connect(self.port, token).map_err(|e| match e {
            ConnectError::NoAnswer(_) => NOT_RUNNING,
            ConnectError::NotProven => WRONG_TOKEN,
        })?;
        self.connections += 1;
        let (number, back) = (self.connections, self.back.clone());
        let started = thread::Builder::new().spawn(move || listen(reader, number, &back));
        if started.is_err() {
            writer.disconnect();
            return Err(NOT_RUNNING);
        }
        log("Connected to OpenPlay");
        self.connection = Some(Connection {
            writer: Arc::new(writer),
            number,
            next_id: 1,
        });
        if self.look {
            self.say(|writer| writer.look(true));
        }
        Ok(())
    }

    /// Writes to OpenPlay. If that fails the connection is over.
    fn say(&mut self, write: impl FnOnce(&ClientWriter) -> std::io::Result<()>) {
        let Some(connection) = &self.connection else {
            return;
        };
        if write(&connection.writer).is_err() {
            self.lost();
        }
    }

    fn hang_up(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.writer.disconnect();
        }
        for open in &self.sends {
            open.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The connection is over: its receivers and its sends go with it.
    fn lost(&mut self) {
        log("The connection to OpenPlay is over");
        self.hang_up();
        for peer in std::mem::take(&mut self.peers) {
            self.events.peer_gone(&peer);
        }
        for open in std::mem::take(&mut self.sends) {
            self.events
                .send(&open.host, SendState::Failed, 0, 0, CLOSED);
        }
        self.retry_after = FIRST_RETRY;
        self.retry_at = Instant::now() + self.retry_after;
        self.refused = NOT_RUNNING;
    }

    fn fail(&mut self, id: &SendId, reason: &str) {
        self.events.send(id, SendState::Failed, 0, 0, reason);
    }

    /// NekoDrop asks to send the files at these paths to a receiver.
    fn send(&mut self, host: SendId, peer: &Value, paths: &Value) {
        // One id cannot name two sends. Left unanswered, NekoDrop would wait
        // for ever; answered for the new one only, it would take the open one
        // for failed while it went on. So the open one ends, for both sides.
        if let Some(open) = self.sends.iter().find(|open| open.host == host) {
            log("An id of an open send came again; that send was stopped");
            return self.stop(open.id, SAME_ID);
        }
        // OpenPlay has one send open at a time. Refused here, a further one
        // opens no file and costs OpenPlay nothing.
        if !self.sends.is_empty() {
            return self.fail(&host, ONE_AT_A_TIME);
        }
        let (Some(peer), Some(paths)) = (peer.as_str(), paths.as_array()) else {
            return self.fail(&host, BAD_REQUEST);
        };
        let limits = Limits::default();
        if paths.len() > limits.max_files {
            return self.fail(&host, TOO_MANY);
        }
        let mut items = Vec::with_capacity(paths.len());
        let mut files = Vec::with_capacity(paths.len());
        let mut total: u64 = 0;
        for path in paths {
            let Some(path) = path.as_str() else {
                return self.fail(&host, BAD_REQUEST);
            };
            let (item, outgoing): (FileItem, Outgoing) = match files::open(Path::new(path)) {
                Ok(opened) => opened,
                Err(Refused::NotAFile) => return self.fail(&host, NOT_A_FILE),
                Err(Refused::Unreadable) => return self.fail(&host, UNREADABLE),
                Err(Refused::Name) => return self.fail(&host, BAD_NAME),
                Err(Refused::Elsewhere) => return self.fail(&host, ELSEWHERE),
            };
            total = total.saturating_add(item.size);
            if total > limits.max_total_bytes {
                return self.fail(&host, TOO_BIG);
            }
            items.push(item);
            files.push(outgoing);
        }
        if self.connection.is_none() {
            // No more often than the wait between two tries allows, however
            // many sends come.
            if Instant::now() < self.retry_at {
                return self.fail(&host, self.refused);
            }
            if let Some(refused) = self.reach() {
                return self.fail(&host, refused);
            }
        }
        let Some(connection) = &mut self.connection else {
            return self.fail(&host, NOT_RUNNING);
        };
        let id = connection.next_id;
        let ask = ClientMessage::Send {
            id,
            peer: peer.to_string(),
            files: items,
        };
        // A longer line would make OpenPlay hang up on everything.
        let fits = serde_json::to_vec(&ask).is_ok_and(|line| line.len() <= MAX_CONTROL_LINE);
        let ClientMessage::Send {
            peer, files: items, ..
        } = ask
        else {
            return;
        };
        if !fits {
            return self.fail(&host, BAD_NAME);
        }
        connection.next_id += 1;
        self.sends.push(Open {
            host: host.clone(),
            id,
            files: Some(files),
            stop: Arc::new(AtomicBool::new(false)),
            cancelled: false,
        });
        // Until OpenPlay's user has answered there is nothing more to tell.
        self.events.send(&host, SendState::Sending, 0, total, "");
        // If this fails, `lost` ends the send like every other.
        self.say(|writer| writer.send(id, &peer, items));
    }

    fn server(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::Peer { id, name } => {
                let known = self.peers.contains(&id);
                if !known && (self.peers.len() >= MAX_PEERS || id.len() > MAX_PEER_ID) {
                    return;
                }
                self.events.peer(&id, &shown_name(&name));
                if !known {
                    self.peers.push(id);
                }
            }
            ServerMessage::PeerGone { id } => {
                // Only of a receiver NekoDrop was told about.
                if let Some(place) = self.peers.iter().position(|peer| *peer == id) {
                    self.peers.swap_remove(place);
                    self.events.peer_gone(&id);
                }
            }
            ServerMessage::Ready { id } => self.hand_over(id),
            ServerMessage::Send {
                id,
                state,
                done,
                total,
                reason,
            } => {
                let Some(place) = self.sends.iter().position(|open| open.id == id) else {
                    return;
                };
                let reason = match (state, reason) {
                    (SendState::Failed, reason) => words(reason.unwrap_or(Reason::Other)),
                    _ => "",
                };
                self.events
                    .send(&self.sends[place].host, state, done, total, reason);
                if state != SendState::Sending {
                    let over = self.sends.swap_remove(place);
                    over.stop.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// OpenPlay's user pressed Send: the bytes may go, on a thread of their
    /// own so that a cancel is still heard.
    fn hand_over(&mut self, id: u64) {
        let Some(connection) = &self.connection else {
            return;
        };
        let Some(open) = self.sends.iter_mut().find(|open| open.id == id) else {
            return;
        };
        let Some(files) = open.files.take() else {
            return;
        };
        let (writer, stop) = (Arc::clone(&connection.writer), Arc::clone(&open.stop));
        let (number, back) = (connection.number, self.back.clone());
        let started = thread::Builder::new().spawn(move || {
            if files::pump(&writer, id, files, &stop) == Pumped::FileFailed {
                // Nobody hears it if the plugin is going away, which is fine.
                let _ = back.send(Event::FileFailed(number, id));
            }
        });
        if started.is_err() {
            self.stop(id, UNREADABLE);
        }
    }

    /// Ends a send from this side: NekoDrop is told why, and OpenPlay that it
    /// is taken back.
    fn stop(&mut self, id: u64, reason: &str) {
        let Some(place) = self.sends.iter().position(|open| open.id == id) else {
            return;
        };
        let over = self.sends.swap_remove(place);
        over.stop.store(true, Ordering::Relaxed);
        self.events
            .send(&over.host, SendState::Failed, 0, 0, reason);
        if !over.cancelled {
            self.say(|writer| writer.cancel(id));
        }
    }
}

/// Reads what OpenPlay says until the connection is over.
fn listen(mut reader: ClientReader, number: u64, back: &SyncSender<Event>) {
    while let Ok(Some(message)) = reader.next() {
        if back.send(Event::Server(number, message)).is_err() {
            return;
        }
    }
    let _ = back.send(Event::Closed(number));
}

/// OpenPlay's reason for a failed send, for the user of NekoDrop.
fn words(reason: Reason) -> &'static str {
    match reason {
        Reason::Busy => "OpenPlay is busy with another send",
        Reason::Wait => "A send was refused in OpenPlay a moment ago. Try again later",
        Reason::NoPeer => "That receiver is no longer there",
        Reason::NoFiles => "There is no file to send",
        Reason::TooManyFiles => TOO_MANY,
        Reason::TooBig => TOO_BIG,
        Reason::BadName => BAD_NAME,
        Reason::Stalled => "The files did not reach OpenPlay in time",
        Reason::Disk => "OpenPlay could not keep the files, the disk may be full",
        Reason::CannotStart => "OpenPlay could not reach that receiver",
        Reason::NotSent => "The files were not sent. The OpenPlay window says why",
        Reason::Other => "OpenPlay could not send the files",
    }
}

/// The port in the settings, if it is one.
fn port_in(values: &Map<String, Value>) -> Option<u16> {
    let port = values.get("port")?;
    let port = match port.as_u64() {
        Some(port) => u16::try_from(port).ok(),
        // A settings page may write a whole number as 7295.0.
        None => port
            .as_f64()
            .filter(|port| port.fract() == 0.0 && (0.0..=65535.0).contains(port))
            .map(|port| port as u16),
    };
    // The manifest allows 1024 and up. Lower ones belong to the system's own
    // services, which this plugin has no business to call.
    port.filter(|&port| port >= LOWEST_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_name_has_no_control_character_and_is_cut_between_characters() {
        assert_eq!(shown_name("Board"), "Board");
        assert_eq!(
            shown_name("a\u{0}b\tc\r\nd\u{7f}e\u{85}f\u{1b}[0m"),
            "abcdef[0m"
        );
        let long = shown_name(&"é".repeat(1000));
        assert_eq!(long, "é".repeat(MAX_NAME_CHARS));
        assert_eq!(shown_name("\n"), "");
    }

    #[test]
    fn only_a_port_a_program_of_the_user_can_have_is_taken_from_the_settings() {
        let port =
            |value: Value| port_in(serde_json::json!({ "port": value }).as_object().unwrap());
        assert_eq!(port(7295.into()), Some(7295));
        assert_eq!(port(7295.0.into()), Some(7295));
        assert_eq!(port(1024.into()), Some(1024));
        assert_eq!(port(65535.into()), Some(65535));
        // Below 1024 are the ports of the system's own services.
        for bad in [
            0.into(),
            1.into(),
            80.into(),
            445.into(),
            1023.into(),
            1023.0.into(),
        ] {
            assert_eq!(port(bad), None);
        }
        for bad in [
            65536.into(),
            (-7295).into(),
            7295.5.into(),
            "7295".into(),
            Value::Null,
        ] {
            assert_eq!(port(bad), None);
        }
        assert_eq!(port_in(&Map::new()), None);
    }
}
