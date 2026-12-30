//! One client's connection: the handshake, then its messages and its bytes.
//!
//! Whatever is not exactly the protocol closes the connection, with no
//! message about it.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::time::Instant;
use tracing::warn;

use crate::handshake::{admit, to_line};
use crate::line::Lines;
use crate::message::{
    ClientMessage, FileItem, Reason, ServerMessage, MAX_CONTROL_LINE, MAX_DATA_BYTES,
};
use crate::server::Shared;
use crate::spool::{Spool, SpooledFiles};
use crate::state::{ClientId, Command, Ticket, OUT_QUEUE};

/// Commands that may wait. There are at most two for each send.
const COMMAND_QUEUE: usize = 8;

/// How long one message may take to be taken by the client.
const WRITE_LIMIT: Duration = Duration::from_secs(10);

/// Messages other than `data` accepted in a second. More is a flood.
const MESSAGES_PER_SECOND: u32 = 20;

/// `data` lines read in a second. At full size that is 1 GiB; a client that
/// sends smaller ones is slowed down, not dropped.
const DATA_PER_SECOND: u32 = 4096;

/// Takes the client off the list however its connection ends.
struct Leave<P: Clone + Send + 'static>(Arc<Shared<P>>, ClientId);

impl<P: Clone + Send + 'static> Drop for Leave<P> {
    fn drop(&mut self) {
        let client = self.1;
        self.0.change(|state, now| state.leave(client, now));
    }
}

/// Runs a connection to its end. `unproven` is its place among the callers
/// that have not proved the token, given back as soon as it has.
pub(crate) async fn run<P: Clone + Send + 'static>(
    stream: TcpStream,
    shared: Arc<Shared<P>>,
    unproven: OwnedSemaphorePermit,
) {
    // Small messages must not wait for each other.
    let _ = stream.set_nodelay(true);
    let (reader, mut writer) = stream.into_split();
    let mut lines = Lines::new(reader);
    let (token, epoch) = shared.token();
    let admitted = tokio::time::timeout(
        shared.timing.handshake,
        admit(&mut lines, &mut writer, &token, shared.port),
    )
    .await;
    if !matches!(admitted, Ok(true)) {
        return;
    }
    let (out_tx, out) = mpsc::channel(OUT_QUEUE);
    let (commands_tx, commands) = mpsc::channel(COMMAND_QUEUE);
    let Some(client) = shared.change(|state, _| state.join(epoch, out_tx, commands_tx)) else {
        return;
    };
    drop(unproven);
    let _leave = Leave(Arc::clone(&shared), client);
    // Whichever ends first ends the other.
    tokio::select! {
        _ = write(writer, out) => {}
        () = serve(&shared, client, lines, commands) => {}
    }
}

/// Writes the messages for the client, until it is dropped from the list or
/// does not take one in time.
async fn write(
    mut writer: impl AsyncWrite + Unpin,
    mut out: mpsc::Receiver<ServerMessage>,
) -> io::Result<()> {
    while let Some(message) = out.recv().await {
        tokio::time::timeout(WRITE_LIMIT, writer.write_all(&to_line(&message))).await??;
    }
    Ok(())
}

/// Counts per second, for one kind of message.
struct Rate {
    most: u32,
    since: Instant,
    count: u32,
}

impl Rate {
    fn new(most: u32) -> Self {
        Self {
            most,
            since: Instant::now(),
            count: 0,
        }
    }

    /// Counts one. The time until the next second begins, if this one is full.
    fn over(&mut self) -> Option<Duration> {
        let gone = self.since.elapsed();
        if gone >= Duration::from_secs(1) {
            self.since = Instant::now();
            self.count = 0;
        }
        self.count += 1;
        (self.count > self.most).then(|| Duration::from_secs(1).saturating_sub(gone))
    }
}

/// The files being written.
struct Sink {
    paths: Vec<PathBuf>,
    open: Option<tokio::fs::File>,
    // Last, so that the open file is closed before its folder is deleted.
    spool: Spool,
}

/// The bytes of one allowed send as they come in. What may come next is known
/// at every moment, also after the send is over: then the client may not know
/// it yet, and its bytes are read and thrown away.
struct Upload {
    ticket: Ticket,
    id: u64,
    files: Arc<[FileItem]>,
    /// The file whose bytes come next; past the last one when all are here.
    file: usize,
    /// Bytes of it still to come.
    left: u64,
    /// Bytes still to come of the `data` line read last.
    raw: usize,
    /// `None` once the send is over.
    sink: Option<Sink>,
    /// When something last came.
    heard: Instant,
}

impl Upload {
    fn new(ticket: Ticket, id: u64, files: Arc<[FileItem]>, spool: Spool) -> Self {
        Self {
            ticket,
            id,
            left: files.first().map_or(0, |f| f.size),
            files,
            file: 0,
            raw: 0,
            sink: Some(Sink {
                paths: Vec::new(),
                open: None,
                spool,
            }),
            heard: Instant::now(),
        }
    }

    /// Whether a `data` line is the one that may come next.
    fn accepts(&self, id: u64, file: usize, len: usize) -> bool {
        id == self.id
            && file == self.file
            && file < self.files.len()
            && (1..=MAX_DATA_BYTES).contains(&len)
            && len as u64 <= self.left
    }

    /// Closes files that are whole and makes the next one, empty ones too.
    async fn settle(&mut self) -> io::Result<()> {
        while let Some(item) = self.files.get(self.file) {
            if let Some(sink) = &mut self.sink {
                if sink.open.is_none() {
                    let (file, path) = sink.spool.create_file(self.file, &item.name)?;
                    sink.open = Some(tokio::fs::File::from_std(file));
                    sink.paths.push(path);
                }
                if self.left == 0 {
                    if let Some(mut file) = sink.open.take() {
                        // The last write may fail only here (a full disk).
                        file.flush().await?;
                    }
                }
            }
            if self.left > 0 {
                break;
            }
            self.file += 1;
            self.left = self.files.get(self.file).map_or(0, |f| f.size);
        }
        Ok(())
    }

    /// Takes in bytes of the `data` line read last.
    async fn take(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.raw -= bytes.len();
        self.left -= bytes.len() as u64;
        self.heard = Instant::now();
        if let Some(file) = self.sink.as_mut().and_then(|s| s.open.as_mut()) {
            file.write_all(bytes).await?;
        }
        self.settle().await
    }

    /// The files, once all bytes are here.
    fn finished(&mut self) -> Option<SpooledFiles> {
        if self.file < self.files.len() {
            return None;
        }
        self.sink
            .take()
            .map(|sink| SpooledFiles::new(sink.spool, sink.paths))
    }
}

enum Input {
    Line(Vec<u8>),
    Bytes(Vec<u8>),
}

/// What comes next on the socket. Loses nothing if it is dropped half way.
async fn input<R: AsyncRead + Unpin>(lines: &mut Lines<R>, raw: usize) -> io::Result<Input> {
    if raw > 0 {
        lines.bytes(raw).await.map(Input::Bytes)
    } else {
        lines.line(MAX_CONTROL_LINE).await.map(Input::Line)
    }
}

/// Reads one proven client until it leaves, breaks the protocol, or is
/// dropped from the list.
async fn serve<P: Clone + Send + 'static, R: AsyncRead + Unpin>(
    shared: &Shared<P>,
    client: ClientId,
    mut lines: Lines<R>,
    mut commands: mpsc::Receiver<Command>,
) {
    let mut upload: Option<Upload> = None;
    let mut messages = Rate::new(MESSAGES_PER_SECOND);
    let mut data = Rate::new(DATA_PER_SECOND);
    loop {
        let raw = upload.as_ref().map_or(0, |u| u.raw);
        let quiet_since = upload
            .as_ref()
            .filter(|u| u.sink.is_some())
            .map(|u| u.heard);
        let stalled = async {
            match quiet_since {
                Some(at) => tokio::time::sleep_until(at + shared.timing.stall).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(Command::Discard(ticket)) => {
                    if let Some(upload) = upload.as_mut().filter(|u| u.ticket == ticket) {
                        upload.sink = None;
                    }
                }
                Some(Command::Begin { ticket, id, files }) => {
                    upload = begin(shared, ticket, id, files).await;
                }
            },
            read = input(&mut lines, raw) => match read {
                Err(_) => return,
                Ok(Input::Bytes(bytes)) => {
                    let Some(upload) = &mut upload else { return };
                    let live = upload.sink.is_some();
                    let kept = upload.take(&bytes).await;
                    if live {
                        shared.change(|state, _| state.received(upload.ticket, bytes.len() as u64));
                        settle_with(shared, upload, kept);
                    }
                }
                Ok(Input::Line(line)) => {
                    // The text of a parse error may hold a name: not logged.
                    let Ok(message) = serde_json::from_slice(&line) else { return };
                    if let ClientMessage::Data { id, file, len } = message {
                        let Some(upload) = upload.as_mut().filter(|u| u.accepts(id, file, len))
                        else {
                            return;
                        };
                        upload.raw = len;
                        if let Some(wait) = data.over() {
                            tokio::time::sleep(wait).await;
                        }
                        continue;
                    }
                    if messages.over().is_some() {
                        return;
                    }
                    let fine = shared.change(|state, now| match message {
                        ClientMessage::Look { on } => {
                            state.look(client, on, now);
                            true
                        }
                        ClientMessage::Send { id, peer, files } => {
                            state.ask(client, id, &peer, files, now)
                        }
                        ClientMessage::Cancel { id } => {
                            state.cancel(client, id, now);
                            true
                        }
                        ClientMessage::Data { .. } => false,
                    });
                    if !fine {
                        return;
                    }
                }
            },
            () = stalled => {
                if let Some(upload) = &mut upload {
                    upload.sink = None;
                    shared.change(|state, now| state.fail(upload.ticket, Reason::Stalled, now));
                }
            }
        }
    }
}

/// Makes the folder for an allowed send, and only then tells the client that
/// its bytes may come.
async fn begin<P: Clone + Send + 'static>(
    shared: &Shared<P>,
    ticket: Ticket,
    id: u64,
    files: Arc<[FileItem]>,
) -> Option<Upload> {
    let mut upload = match Spool::create(&shared.root) {
        Ok(spool) => Upload::new(ticket, id, files, spool),
        Err(e) => {
            warn!(kind = ?e.kind(), "No folder could be made for a local send");
            shared.change(|state, now| state.fail(ticket, Reason::Disk, now));
            return None;
        }
    };
    let made = upload.settle().await;
    if made.is_ok() && !shared.change(|state, now| state.ready(ticket, now)) {
        return None;
    }
    settle_with(shared, &mut upload, made);
    Some(upload)
}

/// Hands the files over when all are here, or ends the send if they could not
/// be kept.
fn settle_with<P: Clone + Send + 'static>(
    shared: &Shared<P>,
    upload: &mut Upload,
    kept: io::Result<()>,
) {
    let ticket = upload.ticket;
    if let Err(e) = kept {
        warn!(kind = ?e.kind(), "The bytes of a local send could not be kept");
        upload.sink = None;
        shared.change(|state, now| state.fail(ticket, Reason::Disk, now));
    } else if let Some(files) = upload.finished() {
        shared.change(|state, now| state.arrived(ticket, files, now));
    }
}
