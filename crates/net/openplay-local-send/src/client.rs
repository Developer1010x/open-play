//! The half a helper program uses: [`connect`], then a [`ClientWriter`] and a
//! [`ClientReader`] for two threads. Plain blocking sockets, no runtime.
//!
//! ```no_run
//! use openplay_local_send::{client, FileItem, ServerMessage, Token, DEFAULT_LOCAL_SEND_PORT};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let token = Token::parse(&std::env::var("OPENPLAY_LOCAL_SEND_TOKEN")?).ok_or("not a token")?;
//! let (writer, mut reader) = client::connect(DEFAULT_LOCAL_SEND_PORT, &token)?;
//! writer.look(true)?;
//! while let Some(message) = reader.next()? {
//!     match message {
//!         ServerMessage::Peer { id, .. } => {
//!             let file = FileItem { name: "a.txt".into(), size: 5 };
//!             writer.send(1, &id, vec![file])?; // OpenPlay now asks its user
//!         }
//!         ServerMessage::Ready { id } => writer.data(id, 0, b"hello")?,
//!         _ => {}
//!     }
//! }
//! # Ok(())
//! # }
//! ```

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::handshake::{to_line, Greeting, MAX_HELLO_LINE};
use crate::message::{ClientMessage, FileItem, ServerMessage, MAX_CONTROL_LINE, MAX_DATA_BYTES};
use crate::token::Token;

/// How long connecting and the handshake may take together.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// How long one write may wait for OpenPlay to read. OpenPlay itself gives a
/// send up after 60 seconds without a byte.
const WRITE_LIMIT: Duration = Duration::from_secs(30);

/// Why there is no connection.
#[derive(Debug, Error)]
pub enum ConnectError {
    /// Nothing answers on the port, or it hung up. OpenPlay does so when the
    /// switch is off, and when too many programs are connected.
    #[error("OpenPlay does not answer on this port")]
    NoAnswer(#[source] io::Error),
    /// Something answers and did not prove that it has the token: an old
    /// token, or another program on OpenPlay's port. It was told nothing.
    #[error("what answers on this port does not have the token")]
    NotProven,
}

/// Connects to the OpenPlay app of this computer: 127.0.0.1, nowhere else.
pub fn connect(port: u16, token: &Token) -> Result<(ClientWriter, ClientReader), ConnectError> {
    connect_with(port, token, WRITE_LIMIT)
}

pub(crate) fn connect_with(
    port: u16,
    token: &Token,
    write_limit: Duration,
) -> Result<(ClientWriter, ClientReader), ConnectError> {
    let deadline = Instant::now() + CONNECT_LIMIT;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream =
        TcpStream::connect_timeout(&address, CONNECT_LIMIT).map_err(ConnectError::NoAnswer)?;
    let line = greet(&mut stream, deadline).map_err(ConnectError::NoAnswer)?;
    let (greeting, line) = line;
    let proof = greeting
        .answer(&line, token, port)
        .ok_or(ConnectError::NotProven)?;
    let ready = || -> io::Result<(ClientWriter, ClientReader)> {
        stream.write_all(&proof)?;
        stream.set_read_timeout(None)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(write_limit))?;
        let reader = ClientReader {
            stream: BufReader::new(stream.try_clone()?),
        };
        let writer = ClientWriter {
            closer: stream.try_clone()?,
            stream: Mutex::new(stream),
        };
        Ok((writer, reader))
    };
    ready().map_err(ConnectError::NoAnswer)
}

/// Says hello and reads one line back, byte by byte: what follows the line is
/// for the [`ClientReader`].
fn greet(stream: &mut TcpStream, deadline: Instant) -> io::Result<(Greeting, Vec<u8>)> {
    let greeting = Greeting::new();
    stream.write_all(&greeting.hello())?;
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            return Ok((greeting, line));
        }
        if line.len() == MAX_HELLO_LINE {
            // Not our server, which `answer` will say.
            return Ok((greeting, Vec::new()));
        }
        line.push(byte[0]);
    }
}

/// Sends messages. Can be shared between threads: each message goes out whole.
/// Dropping both halves closes the connection, which cancels an open send.
///
/// A write waits at most 30 seconds for OpenPlay to read. After an error the
/// connection is of no more use, since part of a message may have gone:
/// [`disconnect`](Self::disconnect) and connect again.
pub struct ClientWriter {
    stream: Mutex<TcpStream>,
    /// The same socket, outside the lock: hanging up must not wait for a
    /// write that is stuck.
    closer: TcpStream,
}

impl ClientWriter {
    fn write(&self, message: &ClientMessage, raw: &[u8]) -> io::Result<()> {
        let mut bytes = to_line(message);
        bytes.extend_from_slice(raw);
        self.stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_all(&bytes)
    }

    /// Starts or stops hearing about receivers.
    pub fn look(&self, on: bool) -> io::Result<()> {
        self.write(&ClientMessage::Look { on }, &[])
    }

    /// Asks to send `files` to the receiver `peer`. Each `id` must be
    /// higher than those before it on this connection, or the endpoint hangs
    /// up. Nothing may follow until `ready` comes, which can
    /// take as long as the person takes.
    pub fn send(&self, id: u64, peer: &str, files: Vec<FileItem>) -> io::Result<()> {
        let peer = peer.to_string();
        self.write(&ClientMessage::Send { id, peer, files }, &[])
    }

    /// Takes a send back.
    pub fn cancel(&self, id: u64) -> io::Result<()> {
        self.write(&ClientMessage::Cancel { id }, &[])
    }

    /// Sends bytes of the file at place `file`, in as many messages as they
    /// need. Files go in order, and exactly as many bytes as were announced.
    pub fn data(&self, id: u64, file: usize, bytes: &[u8]) -> io::Result<()> {
        for part in bytes.chunks(MAX_DATA_BYTES) {
            let len = part.len();
            self.write(&ClientMessage::Data { id, file, len }, part)?;
        }
        Ok(())
    }

    /// Closes the connection now. A [`ClientReader::next`] that waits ends,
    /// and so does a write that waits.
    pub fn disconnect(&self) {
        // An error says that it is closed already.
        let _ = self.closer.shutdown(Shutdown::Both);
    }
}

/// Receives messages.
pub struct ClientReader {
    stream: BufReader<TcpStream>,
}

impl ClientReader {
    /// Makes a read give up with an error. Only the tests need it: a helper
    /// program waits for as long as a person takes to answer.
    #[cfg(test)]
    pub(crate) fn wait_at_most(&self, limit: Duration) -> io::Result<()> {
        self.stream.get_ref().set_read_timeout(Some(limit))
    }

    /// Waits for the next message. `None` when OpenPlay closed the connection:
    /// it was switched off, it has a new token, or this program broke the
    /// protocol.
    // Not an `Iterator`: an error must not be mistaken for the end.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> io::Result<Option<ServerMessage>> {
        let mut line = Vec::new();
        let read = (&mut self.stream)
            .take(MAX_CONTROL_LINE as u64 + 1)
            .read_until(b'\n', &mut line);
        match read {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            // Closed with bytes of ours unread.
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => return Ok(None),
            Err(e) => return Err(e),
        }
        if line.pop() != Some(b'\n') {
            return Ok(None);
        }
        serde_json::from_slice(&line)
            .map(Some)
            .map_err(|_| io::Error::other("not a message of OpenPlay"))
    }
}
