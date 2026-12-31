//! The Print Inbox itself: the listener, the eight IPP operations, and the
//! hand-over to the caller.
//!
//! A job is written to the private spool, then the caller sees
//! [`State::Asked`] and nothing more happens until it calls
//! [`PrintInbox::accept`] or [`PrintInbox::refuse`] for that job. Only
//! `accept` writes into the folder where files are saved, and only with Quick
//! Send's rules: a sanitised name, a new file, never over another. The
//! document is checked by its first bytes and never opened or parsed.
//!
//! Logs hold the sender's address and the size, never a name.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::net::SocketAddr;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use openplay_abilities::quick_send::{install, DestError, STALE_TEMP_AGE};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};

use crate::advertise::Advertiser;
use crate::attr::{op, status, tag, Message};
use crate::gate::{
    Format, Gate, Held, JobError, JobId, JobState, Origin, Refused, State, CREATE_WAIT,
};
use crate::http::{Body, Conn, HttpError, RawHead};
use crate::name::file_name;
use crate::printer::{requested, BadName, Printer, JPEG, PATH, PDF};
use crate::spool::{half_file_name, new_private_file, remove_stale_half_files, Spool};

/// Most connections at once, and most from one [`Origin`] (an IPv4 address
/// or an IPv6 /64 network).
pub const MAX_CONNECTIONS: usize = 16;
pub const MAX_CONNECTIONS_PER_ADDRESS: usize = 4;
/// A document that has not arrived in full after this long is given up, so
/// that a sender who sends a byte now and then cannot hold the one place.
/// The largest document, 64 MiB, takes 4 minutes 28 seconds at 2 Mbit/s;
/// a sender slower than that with a document that large is cut off.
pub const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What the caller decides.
#[derive(Debug, Clone)]
pub struct Config {
    /// The printer name a phone lists, for example "OpenPlay on Den".
    pub name: String,
    /// Random, made once by the caller and kept between runs.
    pub uuid: [u8; 16],
    /// Where to listen. Port 0 takes a free port.
    pub bind: SocketAddr,
    /// A folder of the caller's own, for nothing else, on the user's disk.
    pub spool_dir: PathBuf,
    /// Where an accepted job is saved (Downloads). It must exist.
    pub save_dir: PathBuf,
    /// Announce the printer over mDNS. Without it only a device that is given
    /// the address can print.
    pub advertise: bool,
    /// The shortest time between two questions:
    /// [`MIN_QUESTION_GAP`](crate::gate::MIN_QUESTION_GAP). Less only in a
    /// test.
    pub question_gap: Duration,
}

/// Why the Print Inbox did not start.
#[derive(Debug, Error)]
pub enum StartError {
    #[error(transparent)]
    Name(#[from] BadName),
    #[error("cannot listen: {0}")]
    Bind(io::Error),
    #[error("cannot use the spool folder: {0}")]
    Spool(io::Error),
}

/// Why an answer did nothing, or did not save.
#[derive(Debug, Error)]
pub enum AnswerError {
    #[error("no job with this number waits for an answer")]
    NoSuchQuestion,
    #[error("the job could not be saved: {0}")]
    Save(#[from] DestError),
    #[error("the job could not be saved: {0}")]
    Io(#[from] io::Error),
}

struct Shared {
    gate: Mutex<Gate>,
    spool: Spool,
    save_dir: PathBuf,
    printer: Printer,
    /// What the caller shows. Always the gate's latest view: a flood of jobs
    /// replaces the value and never queues anything.
    state: watch::Sender<State>,
    started: Instant,
    per_address: Mutex<HashMap<Origin, usize>>,
}

/// A running Print Inbox. Dropping it stops the listener, ends every
/// connection, takes the announcement down and deletes a job that still
/// waits for its answer.
///
/// Drop it before the program ends, and do not end the program by killing
/// it: taking the announcement down is what tells other computers that the
/// printer is gone (see [`Advertiser`]), and it blocks the dropping thread
/// for a quarter of a second, two seconds at most.
pub struct PrintInbox {
    shared: Arc<Shared>,
    address: SocketAddr,
    advertiser: Option<Advertiser>,
    listener: JoinHandle<()>,
}

impl PrintInbox {
    /// Starts listening and, if asked, announcing. A failed announcement is
    /// logged and is not an error: see [`PrintInbox::is_advertised`].
    ///
    /// The receiver always holds what to show now. While it is
    /// [`State::Receiving`], a job is on its way and holds the one place;
    /// there is nothing to answer. While it is [`State::Asked`], show the question to a person and call
    /// [`PrintInbox::accept`] or [`PrintInbox::refuse`] with their answer;
    /// never answer for them. When it leaves that state without an answer,
    /// the sender took the job back: take the question away. If every
    /// receiver is dropped, nobody can be asked and every job is turned away.
    pub async fn start(config: Config) -> Result<(Self, watch::Receiver<State>), StartError> {
        // The port first: a second Print Inbox on the same port stops here,
        // before it could sweep the spool of the first.
        let listener = TcpListener::bind(config.bind)
            .await
            .map_err(StartError::Bind)?;
        let address = listener.local_addr().map_err(StartError::Bind)?;
        let printer = Printer::new(&config.name, config.uuid, address.port(), &[PDF, JPEG])?;
        let spool = Spool::open(&config.spool_dir).map_err(StartError::Spool)?;
        remove_stale_half_files(&config.save_dir, STALE_TEMP_AGE);
        let advertiser = if config.advertise {
            Advertiser::start(&printer, &[])
                .inspect_err(|why| warn!("the printer is not announced: {why}"))
                .ok()
        } else {
            None
        };
        let (state, receiver) = watch::channel(State::Free);
        let shared = Arc::new(Shared {
            gate: Mutex::new(Gate::new(config.question_gap)),
            spool,
            save_dir: config.save_dir,
            printer,
            state,
            started: Instant::now(),
            per_address: Mutex::new(HashMap::new()),
        });
        let listener = tokio::spawn(accept_loop(listener, shared.clone()));
        info!(port = address.port(), "Print Inbox started");
        let inbox = Self {
            shared,
            address,
            advertiser,
            listener,
        };
        Ok((inbox, receiver))
    }

    /// The address it listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    /// The printer as announced: its name, host name and port.
    pub fn printer(&self) -> &Printer {
        &self.shared.printer
    }

    /// How many questions were raised since the start.
    pub fn questions_asked(&self) -> u64 {
        self.shared.gate().questions()
    }

    /// False if the announcement was not asked for or failed.
    pub fn is_advertised(&self) -> bool {
        self.advertiser.is_some()
    }

    /// The person accepted job `id`: saves it and returns where. Writes a
    /// file, so call it off the async runtime's threads.
    ///
    /// The file is new: a taken name gets " (1)", " (2)"... and nothing is
    /// ever written over. If saving fails the job is gone; the sender has to
    /// print again.
    pub fn accept(&self, id: JobId) -> Result<PathBuf, AnswerError> {
        let shared = &self.shared;
        let held = shared
            .gate()
            .answer(id, true, Instant::now())
            .ok_or(AnswerError::NoSuchQuestion)?;
        let saved = save(&held, &shared.save_dir, id);
        shared.spool.remove(&held.path);
        match &saved {
            Ok(_) => info!(size = held.size, "print job accepted and saved"),
            Err(why) => {
                shared.gate().save_failed(id);
                warn!(size = held.size, "print job accepted but not saved: {why}");
            }
        }
        saved
    }

    /// The person refused job `id`: deletes it. Jobs from the same address
    /// are turned away for a while afterwards.
    pub fn refuse(&self, id: JobId) -> Result<(), AnswerError> {
        let held = self
            .shared
            .gate()
            .answer(id, false, Instant::now())
            .ok_or(AnswerError::NoSuchQuestion)?;
        self.shared.spool.remove(&held.path);
        info!(size = held.size, "print job refused and deleted");
        Ok(())
    }
}

impl Drop for PrintInbox {
    fn drop(&mut self) {
        // Ends the accept loop, and with it every connection it holds.
        self.listener.abort();
        if let Some(path) = self.shared.gate().held_path() {
            self.shared.spool.remove(path);
        }
    }
}

/// Copies the spooled document into a new hidden file in `save_dir` and
/// gives it its name there with Quick Send's `install`.
fn save(held: &Held, save_dir: &Path, id: JobId) -> Result<PathBuf, AnswerError> {
    let half = save_dir.join(half_file_name(id.0));
    // From here on the half file is ours: made new, by us.
    let to = new_private_file(&half)?;
    // The copy is closed when this returns, before the file gets its name
    // or is deleted: Windows may refuse either on a file that is open.
    let copied = (move || {
        let mut to = to;
        io::copy(&mut File::open(&held.path)?, &mut to)?;
        to.sync_all()
    })();
    let installed = copied
        .map_err(AnswerError::from)
        .and_then(|()| Ok(install(&half, save_dir, &held.name)?));
    if installed.is_err() {
        let _ = fs::remove_file(&half);
    }
    installed
}

impl Shared {
    fn gate(&self) -> GateGuard<'_> {
        GateGuard {
            // The gate is left consistent between calls, so a panic elsewhere
            // while it was held does not make it unusable.
            gate: self.gate.lock().unwrap_or_else(|e| e.into_inner()),
            state: &self.state,
        }
    }
}

/// The gate, locked. When it is let go, what the caller shows is brought up
/// to date, still under the lock, so the shown state is never an older one.
struct GateGuard<'a> {
    gate: MutexGuard<'a, Gate>,
    state: &'a watch::Sender<State>,
}

impl Deref for GateGuard<'_> {
    type Target = Gate;
    fn deref(&self) -> &Gate {
        &self.gate
    }
}

impl DerefMut for GateGuard<'_> {
    fn deref_mut(&mut self) -> &mut Gate {
        &mut self.gate
    }
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        let view = self.gate.view();
        self.state.send_if_modified(|shown| {
            let changed = *shown != view;
            if changed {
                *shown = view;
            }
            changed
        });
    }
}

/// One connection's place in the per-address count.
struct Counted {
    shared: Arc<Shared>,
    ip: Origin,
}

impl Counted {
    fn take(shared: &Arc<Shared>, ip: Origin) -> Option<Self> {
        let mut counts = shared.per_address.lock().unwrap_or_else(|e| e.into_inner());
        let count = counts.entry(ip).or_insert(0);
        if *count >= MAX_CONNECTIONS_PER_ADDRESS {
            return None;
        }
        *count += 1;
        Some(Self {
            shared: shared.clone(),
            ip,
        })
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut counts = self
            .shared
            .per_address
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = counts.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.ip);
            }
        }
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    // Dropped with this task, which ends every connection.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(accepted) => accepted,
                    Err(why) => {
                        warn!("accept failed: {why}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                };
                let ip = Origin::of(peer);
                if connections.len() >= MAX_CONNECTIONS {
                    continue;
                }
                let Some(counted) = Counted::take(&shared, ip) else {
                    continue;
                };
                let shared = shared.clone();
                connections.spawn(async move {
                    let _counted = counted;
                    serve(&shared, ip, stream).await;
                });
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

/// Serves requests on one connection until it ends or one is refused.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(shared: &Arc<Shared>, ip: Origin, stream: S) {
    let mut conn = Conn::new(stream);
    loop {
        match request(shared, ip, &mut conn).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(HttpError::Refused(why)) => {
                let _ = conn.respond(why.status(), None, true).await;
                break;
            }
            // The request came, and it was not IPP or not whole.
            Err(
                HttpError::Attr(_)
                | HttpError::Truncated
                | HttpError::BadChunk
                | HttpError::BodyTooLarge,
            ) => {
                let _ = conn.respond(400, None, true).await;
                break;
            }
            Err(HttpError::Closed | HttpError::Timeout | HttpError::Io(_)) => break,
        }
    }
    conn.close().await;
}

/// One request and its response. `Ok(true)`: the connection can go on.
async fn request<S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Arc<Shared>,
    ip: Origin,
    conn: &mut Conn<S>,
) -> Result<bool, HttpError> {
    let head = conn.read_head().await?;
    let head = RawHead::parse(&head)?.check(&shared.printer.host(), PATH)?;
    if head.expect_continue {
        conn.send_continue().await?;
    }
    let mut body = Body::new(head.framing);
    let (request, first) = conn.read_ipp(&mut body).await?;

    let version = if matches!(request.version[0], 1 | 2) {
        request.version
    } else {
        [2, 0]
    };
    let mut response = Message::new(version, status::OK, request.request_id);
    response.code = if version == request.version {
        operation(shared, ip, &request, first, conn, &mut body, &mut response).await
    } else {
        status::VERSION_NOT_SUPPORTED
    };
    // A body with bytes nobody read (a refused document, something after the
    // attributes of an operation that has no document) ends the connection.
    let clean = body.is_done() || matches!(conn.read_body(&mut body, &mut [0u8; 1]).await, Ok(0));
    let close = head.close || !clean;
    conn.respond(200, Some(&response.encode()), close).await?;
    Ok(!close)
}

fn refused_status(why: Refused) -> u16 {
    match why {
        Refused::Busy | Refused::TooSoon => status::BUSY,
        Refused::Cooldown => status::NOT_ACCEPTING_JOBS,
    }
}

fn job_error_status(why: JobError) -> u16 {
    match why {
        JobError::NotFound => status::NOT_FOUND,
        JobError::NotPossible => status::NOT_POSSIBLE,
    }
}

/// The job a request is about: `job-id`, or the number at the end of
/// `job-uri`.
fn job_id(request: &Message) -> Option<JobId> {
    request
        .op_i32("job-id")
        .or_else(|| {
            let (_, number) = request.op_str("job-uri")?.rsplit_once('/')?;
            number.parse().ok()
        })
        .map(JobId)
}

/// The kind of document a request announces, or the status that refuses it.
fn declared_format(request: &Message) -> Result<Option<Format>, u16> {
    if request
        .op_str("compression")
        .is_some_and(|c| !c.eq_ignore_ascii_case("none"))
    {
        return Err(status::COMPRESSION_NOT_SUPPORTED);
    }
    Format::from_declared(request.op_str("document-format"))
        .map_err(|_| status::FORMAT_NOT_SUPPORTED)
}

/// Does what the request asks, fills `response`, and returns its status.
async fn operation<S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Arc<Shared>,
    ip: Origin,
    request: &Message,
    first: Vec<u8>,
    conn: &mut Conn<S>,
    body: &mut Body,
    response: &mut Message,
) -> u16 {
    let printer = &shared.printer;
    let job_group = |response: &mut Message, id: JobId, state: JobState| {
        let (number, reason) = state.ipp();
        response.group(tag::JOB, printer.job_attributes(id.0, number, reason));
    };
    let now = Instant::now();
    match request.code {
        op::GET_PRINTER_ATTRIBUTES => {
            let accepting = !shared.gate().is_busy();
            let up = i32::try_from(shared.started.elapsed().as_secs()).unwrap_or(i32::MAX);
            let all = printer.attributes(accepting, up);
            response.group(tag::PRINTER, requested(request, all));
            status::OK
        }
        op::VALIDATE_JOB => match declared_format(request) {
            Ok(_) => match shared.gate().would_take(ip, now) {
                Ok(()) => status::OK,
                Err(why) => refused_status(why),
            },
            Err(code) => code,
        },
        op::PRINT_JOB => {
            let declared = match declared_format(request) {
                Ok(declared) => declared,
                Err(code) => return code,
            };
            let reserved = shared.gate().reserve(ip, now, true);
            match reserved {
                Ok(id) => {
                    let code = receive(shared, ip, id, request, declared, first, conn, body).await;
                    if code == status::OK {
                        job_group(response, id, JobState::Held);
                    }
                    code
                }
                Err(why) => refused_status(why),
            }
        }
        op::CREATE_JOB => {
            let reserved = shared.gate().reserve(ip, now, false);
            match reserved {
                Ok(id) => {
                    // The place is given back if no document follows.
                    let waiting = shared.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(CREATE_WAIT).await;
                        waiting.gate().expire_created(id, Instant::now());
                    });
                    job_group(response, id, JobState::Incoming);
                    status::OK
                }
                Err(why) => refused_status(why),
            }
        }
        op::SEND_DOCUMENT => {
            let Some(id) = job_id(request) else {
                return status::BAD_REQUEST;
            };
            let started = shared.gate().start_document(id, ip);
            if let Err(why) = started {
                return job_error_status(why);
            }
            let declared = match declared_format(request) {
                Ok(declared) => declared,
                Err(code) => {
                    shared.gate().abort(id, Instant::now());
                    return code;
                }
            };
            let code = receive(shared, ip, id, request, declared, first, conn, body).await;
            if code == status::OK {
                job_group(response, id, JobState::Held);
            }
            code
        }
        op::CANCEL_JOB => {
            let Some(id) = job_id(request) else {
                return status::BAD_REQUEST;
            };
            let canceled = shared.gate().cancel(id, ip, now);
            match canceled {
                Ok(canceled) => {
                    if let Some(path) = canceled.held {
                        shared.spool.remove(&path);
                    }
                    info!(address = %ip.address, "print job cancelled by its sender");
                    status::OK
                }
                Err(why) => job_error_status(why),
            }
        }
        op::GET_JOB_ATTRIBUTES => {
            let Some(id) = job_id(request) else {
                return status::BAD_REQUEST;
            };
            let state = shared.gate().state(id, ip);
            match state {
                Some(state) => {
                    job_group(response, id, state);
                    status::OK
                }
                None => status::NOT_FOUND,
            }
        }
        op::GET_JOBS => {
            // Only the asker's own jobs: the finished ones if it asks for
            // those, else the ones still on their way.
            let finished = request.op_str("which-jobs") == Some("completed");
            let jobs = shared.gate().jobs(ip);
            for (id, state) in jobs {
                let over = !matches!(state, JobState::Incoming | JobState::Held);
                if over == finished {
                    job_group(response, id, state);
                }
            }
            status::OK
        }
        _ => status::OPERATION_NOT_SUPPORTED,
    }
}

/// Receives the document of job `id` into the spool and raises the question.
#[allow(clippy::too_many_arguments)]
async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Arc<Shared>,
    ip: Origin,
    id: JobId,
    request: &Message,
    declared: Option<Format>,
    first: Vec<u8>,
    conn: &mut Conn<S>,
    body: &mut Body,
) -> u16 {
    let spooling = spool_document(shared, id, declared, first, conn, body);
    // Out of time, the unfinished file goes with the dropped future.
    let spooled = tokio::time::timeout(DOCUMENT_TIMEOUT, spooling)
        .await
        .unwrap_or(Err(status::BAD_REQUEST));
    let (path, format, size) = match spooled {
        Ok(spooled) => spooled,
        Err(code) => {
            shared.gate().abort(id, Instant::now());
            info!(address = %ip.address, "print job not taken");
            return code;
        }
    };
    let job_name = request
        .op_str("job-name")
        .or_else(|| request.op_str("document-name"));
    let held = Held {
        path: path.clone(),
        format,
        size,
        name: file_name(job_name, format, SystemTime::now()),
    };
    if shared.state.is_closed() {
        // Nobody is there to be asked, so nobody can accept it. Not the
        // sender's doing: no cooldown.
        let _ = shared.gate().cancel(id, ip, Instant::now());
        shared.spool.remove(&path);
        return status::INTERNAL_ERROR;
    }
    let question = shared.gate().hold(id, held, Instant::now());
    match question {
        Some(_) => {
            info!(address = %ip.address, size, "print job received, waiting for an answer");
            status::OK
        }
        // Cancelled by its sender while it arrived.
        None => {
            shared.spool.remove(&path);
            status::JOB_CANCELED
        }
    }
}

/// Writes the document to a new spool file. The kind is told from the first
/// bytes before anything is written; the rest is copied and never looked at.
async fn spool_document<S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Arc<Shared>,
    id: JobId,
    declared: Option<Format>,
    first: Vec<u8>,
    conn: &mut Conn<S>,
    body: &mut Body,
) -> Result<(PathBuf, Format, u64), u16> {
    let mut start = first;
    let mut step = vec![0u8; 16 * 1024];
    while start.len() < 5 {
        match conn.read_body(body, &mut step).await {
            Ok(0) => break,
            Ok(n) => start.extend_from_slice(&step[..n]),
            Err(_) => return Err(status::BAD_REQUEST),
        }
    }
    if start.is_empty() {
        return Err(status::BAD_REQUEST);
    }
    let format = Format::from_magic(&start).ok_or(status::FORMAT_NOT_SUPPORTED)?;
    if declared.is_some_and(|d| d != format) {
        return Err(status::FORMAT_NOT_SUPPORTED);
    }
    let (path, file) = shared
        .spool
        .create(id.0)
        .map_err(|_| status::INTERNAL_ERROR)?;
    // Before the file, so that the file is closed first when both go.
    let mut unfinished = Unfinished {
        spool: &shared.spool,
        path: Some(path),
    };
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0u64;
    let written: Result<(), u16> = async {
        let mut chunk = start.as_slice();
        loop {
            file.write_all(chunk)
                .await
                .map_err(|_| status::INTERNAL_ERROR)?;
            size += chunk.len() as u64;
            match conn.read_body(body, &mut step).await {
                Ok(0) => break,
                Ok(n) => chunk = &step[..n],
                Err(_) => return Err(status::BAD_REQUEST),
            }
        }
        file.flush().await.map_err(|_| status::INTERNAL_ERROR)
    }
    .await;
    // Waits for a write that is still going on and closes the file, so that
    // it is closed before it is deleted or copied: Windows may refuse to
    // delete a file that is open.
    drop(file.into_std().await);
    written?;
    let path = unfinished.path.take().ok_or(status::INTERNAL_ERROR)?;
    Ok((path, format, size))
}

/// A spool file that is being written. Unless the document arrived in full
/// (`path` taken out), the file is deleted when this goes: on an error, when
/// the document runs out of time, and when the Print Inbox is dropped while
/// the document is on its way.
struct Unfinished<'a> {
    spool: &'a Spool,
    path: Option<PathBuf>,
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            self.spool.remove(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{Attr, Value};
    use tokio::io::{duplex, AsyncReadExt, DuplexStream};

    /// The inside of a Print Inbox with no listener: the tests hand `serve`
    /// one end of an in-memory connection, under a clock they control.
    fn shared(dirs: &Path) -> (Arc<Shared>, watch::Receiver<State>) {
        fs::create_dir(dirs.join("save")).unwrap();
        let (state, receiver) = watch::channel(State::Free);
        let shared = Shared {
            gate: Mutex::new(Gate::new(Duration::ZERO)),
            spool: Spool::open(&dirs.join("spool")).unwrap(),
            save_dir: dirs.join("save"),
            printer: Printer::new("Test", [7; 16], 631, &[PDF, JPEG]).unwrap(),
            state,
            started: Instant::now(),
            per_address: Mutex::new(HashMap::new()),
        };
        (Arc::new(shared), receiver)
    }

    fn sender() -> Origin {
        Origin::of(SocketAddr::from(([192, 168, 1, 9], 50_000)))
    }

    fn connect(shared: &Arc<Shared>) -> (DuplexStream, JoinHandle<()>) {
        let (client, server) = duplex(64 * 1024);
        let shared = shared.clone();
        let serving = tokio::spawn(async move { serve(&shared, sender(), server).await });
        (client, serving)
    }

    /// The head of a request whose body is `length` bytes.
    fn head(length: usize) -> Vec<u8> {
        format!(
            "POST /ipp/print HTTP/1.1\r\nHost: 192.168.1.20\r\n\
             Content-Type: application/ipp\r\nContent-Length: {length}\r\n\r\n"
        )
        .into_bytes()
    }

    fn spooled(dirs: &Path) -> usize {
        fs::read_dir(dirs.join("spool")).unwrap().count()
    }

    #[tokio::test(start_paused = true)]
    async fn a_made_job_with_no_document_gives_the_place_back_by_itself() {
        let dirs = tempfile::tempdir().unwrap();
        let (shared, state) = shared(dirs.path());
        let (mut client, _serving) = connect(&shared);
        let body = Message::new([2, 0], op::CREATE_JOB, 1).encode();
        client.write_all(&head(body.len())).await.unwrap();
        client.write_all(&body).await.unwrap();
        let mut answer = [0u8; 1024];
        assert!(client.read(&mut answer).await.unwrap() > 0);

        let receiving = State::Receiving {
            address: sender().address,
        };
        assert_eq!(*state.borrow(), receiving);
        tokio::time::sleep(CREATE_WAIT - Duration::from_secs(1)).await;
        assert_eq!(*state.borrow(), receiving);
        // No other request comes: the place is given back all the same.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(*state.borrow(), State::Free);
        assert!(shared.gate().in_cooldown(sender(), Instant::now()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_document_that_drips_in_is_given_up_at_the_deadline() {
        let dirs = tempfile::tempdir().unwrap();
        let (shared, mut state) = shared(dirs.path());
        let (mut client, _serving) = connect(&shared);
        let mut request = Message::new([2, 0], op::PRINT_JOB, 1);
        request.push(Attr::new("job-name", Value::name("slow")));
        let attributes = request.encode();
        client
            .write_all(&head(attributes.len() + 10_000_000))
            .await
            .unwrap();
        client.write_all(&attributes).await.unwrap();
        client.write_all(b"%PDF-1.7\n").await.unwrap();
        let started = tokio::time::Instant::now();
        let _drip = tokio::spawn(async move {
            // A byte every 10 s: never idle for long, never finished.
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                if client.write_all(b"x").await.is_err() {
                    return;
                }
            }
        });
        let receiving = |s: &State| matches!(s, State::Receiving { .. });
        state.wait_for(receiving).await.unwrap();
        assert_eq!(spooled(dirs.path()), 1);
        state.wait_for(|s| *s == State::Free).await.unwrap();
        assert_eq!(started.elapsed(), DOCUMENT_TIMEOUT);
        assert_eq!(shared.gate().questions(), 0);
        assert_eq!(spooled(dirs.path()), 0);
        assert!(shared.gate().in_cooldown(sender(), Instant::now()));
    }

    #[tokio::test]
    async fn a_document_on_its_way_is_deleted_when_the_inbox_stops() {
        let dirs = tempfile::tempdir().unwrap();
        let (shared, _state) = shared(dirs.path());
        let (mut client, serving) = connect(&shared);
        let attributes = Message::new([2, 0], op::PRINT_JOB, 1).encode();
        client
            .write_all(&head(attributes.len() + 1_000_000))
            .await
            .unwrap();
        client.write_all(&attributes).await.unwrap();
        client
            .write_all(b"%PDF-1.7\nthe start of it")
            .await
            .unwrap();
        for _ in 0..500 {
            if spooled(dirs.path()) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(spooled(dirs.path()), 1);

        // What dropping a PrintInbox does to every connection.
        serving.abort();
        assert!(serving.await.unwrap_err().is_cancelled());
        assert_eq!(spooled(dirs.path()), 0);
    }
}
