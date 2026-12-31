//! The receiver: TLS listeners on the addresses of one interface, and the
//! three requests `/Discover`, `/Ask` and `/Upload` on each connection.
//!
//! `/Ask` is the consent step. It puts a [`Question`] to the caller and
//! waits; only a person's answer accepts, and a time limit only refuses.
//! `/Upload` is taken only from the address whose offer was accepted, once.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openplay_protocol::check_name;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::advertise::{random_service_id, AdvertiseError, Advertiser, DEFAULT_FLAGS};
use crate::gate::{question, Gate, Outcome, Question, Turned};
use crate::http::{Body, Conn, HttpError};
use crate::limits::Limits;
use crate::message::{ask_answer, discover_answer, parse_ask};
use crate::upload::{
    remove_stale_parts, unpack, ChannelReader, SavedFile, UploadError, STALE_MARGIN,
};

/// The port Apple's own receivers use. Any port works: it is in the mDNS
/// record.
pub const DEFAULT_PORT: u16 = 8770;

/// What a receiver needs to start.
#[derive(Debug, Clone)]
pub struct Config {
    /// The network interface to serve on: `awdl0` on macOS, the interface of
    /// an AWDL program on Linux, the loopback interface in tests.
    pub interface: String,
    /// The TCP port; 0 takes any free one.
    pub port: u16,
    /// The name senders see for this computer.
    pub computer_name: String,
    /// The model name senders are told.
    pub model_name: String,
    /// The folder received files are saved in. It must exist.
    pub dest: PathBuf,
    /// Announce the service over mDNS.
    pub advertise: bool,
    /// The TXT `flags` value of the announcement.
    pub flags: u32,
    pub limits: Limits,
}

impl Config {
    /// The defaults for `interface`, saving into `dest`.
    pub fn new(interface: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        Self {
            interface: interface.into(),
            port: DEFAULT_PORT,
            computer_name: "OpenPlay".into(),
            model_name: "OpenPlay".into(),
            dest: dest.into(),
            advertise: true,
            flags: DEFAULT_FLAGS,
            limits: Limits::default(),
        }
    }
}

/// Why the receiver did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("no network interface with that name has an address")]
    NoInterface,
    #[error("the computer name is not one that can be shown")]
    BadName,
    #[error("the folder for received files is not a directory")]
    BadDest,
    #[error("could not listen on the interface: {0}")]
    Bind(io::Error),
    #[error(transparent)]
    Advertise(#[from] AdvertiseError),
}

/// Which request a sender made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Discover,
    Ask,
    Upload,
    /// Any other method or path.
    Other,
}

/// A request that was answered, and the HTTP status it got. For a log or a
/// probe; nothing depends on it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RequestNote {
    pub address: IpAddr,
    pub request: Request,
    pub status: u16,
}

/// Without the address: `{:?}` is what ends up in a log.
impl std::fmt::Debug for RequestNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestNote")
            .field("request", &self.request)
            .field("status", &self.status)
            .finish()
    }
}

/// The two channels of a running receiver.
pub struct Channels {
    /// Questions and the outcome of every transfer. None of these is ever
    /// thrown away: the receiver waits until this channel has room, so read
    /// it.
    pub events: mpsc::Receiver<Event>,
    /// A note for each answered request. When nobody reads them, or they
    /// come faster than they are read, notes are dropped; a sender can make
    /// as many as it likes, and that must not cost an [`Event`].
    pub requests: mpsc::Receiver<RequestNote>,
}

/// What the receiver tells its caller. No event holds file bytes.
pub enum Event {
    /// A sender offers files. Answer with [`Question::accept`] or
    /// [`Question::refuse`]; until then nothing is received.
    Question(Question),
    /// The question with this id is over without an answer (its time is up,
    /// or the sender left): take it off the screen. An answer to it now
    /// changes nothing.
    Withdrawn { id: u64 },
    /// An accepted transfer was saved.
    Saved {
        address: IpAddr,
        files: Vec<SavedFile>,
    },
    /// An accepted transfer failed; nothing of it was kept.
    Failed { address: IpAddr, error: UploadError },
}

/// Without addresses, names and paths: `{:?}` is what ends up in a log.
/// Read the fields to show them to the person at this computer.
impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Question(q) => q.fmt(f),
            Event::Withdrawn { id } => write!(f, "Withdrawn {{ id: {id} }}"),
            Event::Saved { files, .. } => write!(f, "Saved {{ files: {} }}", files.len()),
            Event::Failed { error, .. } => write!(f, "Failed {{ error: {error:?} }}"),
        }
    }
}

struct Shared {
    computer_name: String,
    model_name: String,
    dest: PathBuf,
    limits: Limits,
    gate: Gate,
    events: mpsc::Sender<Event>,
    requests: mpsc::Sender<RequestNote>,
    /// How many connections each address has open now.
    per_address: Mutex<HashMap<IpAddr, usize>>,
}

/// One of an address's connections; given back when dropped.
struct AddressSlot {
    shared: Arc<Shared>,
    address: IpAddr,
}

impl AddressSlot {
    /// A slot for `address`, unless it has its share of connections already.
    fn take(shared: &Arc<Shared>, address: IpAddr) -> Option<Self> {
        let mut open = shared.per_address.lock().unwrap_or_else(|e| e.into_inner());
        let count = open.entry(address).or_insert(0);
        if *count >= shared.limits.max_per_address {
            return None;
        }
        *count += 1;
        Some(Self {
            shared: Arc::clone(shared),
            address,
        })
    }
}

impl Drop for AddressSlot {
    fn drop(&mut self) {
        let mut open = self
            .shared
            .per_address
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = open.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                // The map never holds more addresses than open connections.
                open.remove(&self.address);
            }
        }
    }
}

/// A running receiver. It stops, and its mDNS record goes, when dropped.
pub struct Receiver {
    addrs: Vec<SocketAddr>,
    service_id: String,
    warnings: Vec<String>,
    tasks: Vec<JoinHandle<()>>,
    _advertiser: Option<Advertiser>,
}

impl Receiver {
    /// Starts listening on every address of `config.interface`, with the
    /// certificate in `tls` (self-signed: `CertificateManager::server_config`
    /// of `openplay-crypto` fits), and announces the service.
    ///
    /// Questions and outcomes arrive on [`Channels::events`]. If nobody
    /// reads it, offers get no question and are turned away when their time
    /// is up.
    pub async fn start(
        config: Config,
        tls: Arc<rustls::ServerConfig>,
    ) -> Result<(Self, Channels), StartError> {
        check_name("computer_name", &config.computer_name).map_err(|_| StartError::BadName)?;
        check_name("model_name", &config.model_name).map_err(|_| StartError::BadName)?;
        if !config.dest.is_dir() {
            return Err(StartError::BadDest);
        }
        let ips = interface_addresses(&config.interface).map_err(StartError::Bind)?;
        if ips.is_empty() {
            return Err(StartError::NoInterface);
        }

        let mut warnings = Vec::new();
        let mut listeners = Vec::new();
        let mut port = config.port;
        let mut last_error = None;
        for (ip, scope) in &ips {
            let addr = match ip {
                IpAddr::V4(v4) => SocketAddr::from((*v4, port)),
                IpAddr::V6(v6) => SocketAddr::V6(SocketAddrV6::new(*v6, port, 0, *scope)),
            };
            match listen(addr, &mut warnings) {
                Ok(listener) => {
                    // With port 0 the first listener's port is used for all.
                    if let Ok(local) = listener.local_addr() {
                        port = local.port();
                    }
                    listeners.push(listener);
                }
                Err(e) => last_error = Some(e),
            }
        }
        if listeners.is_empty() {
            return Err(StartError::Bind(last_error.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::AddrNotAvailable, "no address")
            })));
        }
        let addrs: Vec<SocketAddr> = listeners
            .iter()
            .filter_map(|l| l.local_addr().ok())
            .collect();

        let service_id = random_service_id();
        let advertiser = if config.advertise {
            #[cfg(not(target_os = "macos"))]
            let advertiser = {
                let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
                Advertiser::start(&config.interface, &ips, &service_id, port, config.flags)?
            };
            #[cfg(target_os = "macos")]
            let advertiser = Advertiser::start(&service_id, port, config.flags)?;
            Some(advertiser)
        } else {
            None
        };

        // Half files that a killed run left behind, old enough that no
        // upload still running anywhere can own them. Off the async threads,
        // and not waited for: it only tidies.
        {
            let (dest, limits) = (config.dest.clone(), config.limits.clone());
            tokio::task::spawn_blocking(move || {
                remove_stale_parts(&dest, limits.upload_time + STALE_MARGIN, limits.max_depth)
            });
        }

        let (events, events_rx) = mpsc::channel(32);
        let (requests, requests_rx) = mpsc::channel(64);
        let shared = Arc::new(Shared {
            computer_name: config.computer_name,
            model_name: config.model_name,
            dest: config.dest,
            gate: Gate::new(
                config.limits.grant_time,
                config.limits.refusal_cooldown,
                config.limits.question_gap,
            ),
            limits: config.limits,
            events,
            requests,
            per_address: Mutex::new(HashMap::new()),
        });
        let permits = Arc::new(Semaphore::new(shared.limits.max_connections));
        let acceptor = TlsAcceptor::from(tls);
        let tasks = listeners
            .into_iter()
            .map(|listener| {
                tokio::spawn(accept_loop(
                    listener,
                    acceptor.clone(),
                    Arc::clone(&shared),
                    Arc::clone(&permits),
                ))
            })
            .collect();
        Ok((
            Self {
                addrs,
                service_id,
                warnings,
                tasks,
                _advertiser: advertiser,
            },
            Channels {
                events: events_rx,
                requests: requests_rx,
            },
        ))
    }

    /// The addresses being listened on.
    pub fn local_addrs(&self) -> &[SocketAddr] {
        &self.addrs
    }

    /// The random id the service is announced under.
    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    /// Things that did not stop the start but may stop senders from
    /// reaching this receiver. For a person to read.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        for task in &self.tasks {
            // This also drops the task's connections.
            task.abort();
        }
    }
}

/// The addresses of the interface, each with the scope a link-local IPv6
/// address needs to be bound.
fn interface_addresses(name: &str) -> io::Result<Vec<(IpAddr, u32)>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter(|i| i.name == name)
        .map(|i| {
            let ip = i.ip();
            let link_local = matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local());
            (ip, if link_local { i.index.unwrap_or(0) } else { 0 })
        })
        .collect())
}

/// A listener on exactly `addr`: never on every interface.
fn listen(addr: SocketAddr, warnings: &mut Vec<String>) -> io::Result<TcpListener> {
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    #[cfg(target_os = "macos")]
    if let Err(e) = allow_awdl(&socket) {
        warnings.push(format!(
            "the socket option that lets a program receive on AWDL was refused ({e}); \
             a sender on awdl0 will not reach this receiver"
        ));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = warnings;
    socket.bind(addr)?;
    socket.listen(64)
}

/// macOS keeps traffic that arrives on AWDL away from a socket unless the
/// socket asks for it. The option is in the kernel's private header only
/// (`SO_RECV_ANYIF`, 0x1104 at `SOL_SOCKET`): it is not in the SDK on this
/// machine, so the number is from the published analyses of the protocol
/// and unconfirmed. The test below shows only that the kernel takes it.
#[cfg(target_os = "macos")]
fn allow_awdl(socket: &TcpSocket) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    const SO_RECV_ANYIF: libc::c_int = 0x1104;
    let on: libc::c_int = 1;
    // SAFETY: the descriptor is an open socket owned by `socket` for the
    // whole call, and the value pointer is a live `c_int` of the size given.
    let rc = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            SO_RECV_ANYIF,
            (&raw const on).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

async fn accept_loop(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    shared: Arc<Shared>,
    permits: Arc<Semaphore>,
) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else {
                    // Out of descriptors, most likely: let some close.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                // Over the limit: the connection is dropped here, unread.
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    continue;
                };
                // One address cannot take every place: its third connection
                // is dropped the same way.
                let address = peer.ip().to_canonical();
                let Some(slot) = AddressSlot::take(&shared, address) else {
                    continue;
                };
                let acceptor = acceptor.clone();
                let shared = Arc::clone(&shared);
                conns.spawn(async move {
                    let (_permit, _slot) = (permit, slot);
                    let handshake = timeout(shared.limits.request_time, acceptor.accept(stream));
                    if let Ok(Ok(tls)) = handshake.await {
                        serve(tls, address, &shared).await;
                    }
                });
            }
        }
    }
}

/// An answer: the status, a property list or nothing, and whether the
/// connection must be closed after it.
struct Reply {
    status: u16,
    body: Vec<u8>,
    close: bool,
}

impl Reply {
    fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            body,
            close: false,
        }
    }

    fn status(status: u16) -> Self {
        Self {
            status,
            body: Vec::new(),
            close: false,
        }
    }
}

/// Most bytes read from a sender after an answer that ends the connection.
const DRAIN_BYTES: usize = 4 * 1024 * 1024;
const DRAIN_TIME: Duration = Duration::from_secs(2);

/// Serves the requests of one connection, one after another.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, address: IpAddr, shared: &Shared) {
    let limits = &shared.limits;
    let mut conn = Conn::new(stream);
    let opened = Instant::now();
    let mut requests = 0usize;
    loop {
        // An old connection gets no further request.
        let Some(left) = limits.connection_time.checked_sub(opened.elapsed()) else {
            return;
        };
        let wait = left.min(limits.idle_time);
        let head = match timeout(wait, conn.read_head(limits.max_head_bytes)).await {
            Ok(Ok(Some(head))) => head,
            Ok(Err(HttpError::BadHead | HttpError::HeadTooLong | HttpError::BadLength)) => {
                let _ = conn.answer(400, &[], true).await;
                let _ = timeout(DRAIN_TIME, conn.close_politely(DRAIN_BYTES)).await;
                return;
            }
            _ => return,
        };
        let request = match (head.method.as_str(), head.path.as_str()) {
            ("POST", "/Discover") => Request::Discover,
            ("POST", "/Ask") => Request::Ask,
            ("POST", "/Upload") => Request::Upload,
            _ => Request::Other,
        };
        let mut body = head.body;
        let go = head.expects_continue;
        let reply = match request {
            Request::Discover => discover(&mut conn, &mut body, go, shared).await,
            Request::Ask => ask(&mut conn, &mut body, go, address, shared).await,
            Request::Upload => upload(&mut conn, &mut body, go, address, shared).await,
            Request::Other => Reply::status(404),
        };
        let _ = shared.requests.try_send(RequestNote {
            address,
            request,
            status: reply.status,
        });
        // A body that was not read to its end cannot be followed by a request.
        requests += 1;
        let close =
            reply.close || head.close || body != Body::Done || requests >= limits.max_requests;
        if conn.answer(reply.status, &reply.body, close).await.is_err() {
            // The sender left before it could be told yes: no permission
            // stays behind for whoever has its address next.
            if request == Request::Ask {
                shared.gate.revoke(address);
            }
            return;
        }
        if close {
            let _ = timeout(DRAIN_TIME, conn.close_politely(DRAIN_BYTES)).await;
            return;
        }
    }
}

/// The small body of `/Discover` or `/Ask`, or the status to refuse with.
async fn small_body<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &mut Body,
    go: bool,
    max: usize,
    time: Duration,
) -> Result<Vec<u8>, Reply> {
    if matches!(*body, Body::Length(n) if n > max as u64) {
        return Err(Reply::status(413));
    }
    if go && conn.go_ahead().await.is_err() {
        return Err(Reply::status(400));
    }
    match timeout(time, conn.small_body(body, max)).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(HttpError::BodyTooLarge)) => Err(Reply::status(413)),
        Ok(Err(_)) => Err(Reply::status(400)),
        Err(_) => Err(Reply::status(408)),
    }
}

async fn discover<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &mut Body,
    go: bool,
    shared: &Shared,
) -> Reply {
    let limits = &shared.limits;
    // The body is read to its end, so that the next request can follow, and
    // thrown away unparsed: in "Everyone" mode nothing in it is used, and it
    // comes from a stranger before any consent.
    if let Err(reply) = small_body(
        conn,
        body,
        go,
        limits.max_discover_bytes,
        limits.request_time,
    )
    .await
    {
        return reply;
    }
    Reply::ok(discover_answer(&shared.computer_name, &shared.model_name))
}

async fn ask<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &mut Body,
    go: bool,
    address: IpAddr,
    shared: &Shared,
) -> Reply {
    let limits = &shared.limits;
    let bytes = match small_body(conn, body, go, limits.max_ask_bytes, limits.request_time).await {
        Ok(bytes) => bytes,
        Err(reply) => return reply,
    };
    let Ok(offer) = parse_ask(&bytes, limits.max_files) else {
        return Reply::status(400);
    };
    let turn = match shared.gate.begin_ask(address, Instant::now()) {
        Ok(turn) => turn,
        Err(Turned::Busy) => return Reply::status(503),
        Err(Turned::Cooldown) => return Reply::status(429),
    };
    let id = turn.id;
    let (q, answer) = question(
        id,
        offer.sender_name,
        address,
        offer.files.clone(),
        limits.max_upload_bytes,
    );
    // Wait for a person. The only thing time does here is refuse, and a
    // sender that leaves meanwhile is not waited for.
    let answered = tokio::select! {
        answered = timeout(limits.ask_time, async {
            if shared.events.send(Event::Question(q)).await.is_err() {
                return None;
            }
            answer.await.ok()
        }) => Some(answered),
        () = conn.peer_left(limits.max_head_bytes) => None,
    };
    // Never dropped: a prompt left on the screen for a question that is
    // over would be answered for nothing.
    let withdraw = async {
        let _ = shared.events.send(Event::Withdrawn { id }).await;
    };
    let (outcome, reply) = match answered {
        Some(Ok(Some(true))) => (
            Outcome::Accepted(offer.files),
            Reply::ok(ask_answer(&shared.computer_name, &shared.model_name)),
        ),
        Some(Ok(Some(false))) => (Outcome::Refused, Reply::status(403)),
        // The question was dropped, or nobody is there to be asked.
        Some(Ok(None)) => (Outcome::Unanswered, Reply::status(403)),
        Some(Err(_)) => {
            withdraw.await;
            (Outcome::TimedOut, Reply::status(408))
        }
        // The sender left: nothing is granted, whatever is answered now.
        None => {
            withdraw.await;
            (
                Outcome::Unanswered,
                Reply {
                    close: true,
                    ..Reply::status(408)
                },
            )
        }
    };
    turn.finish(outcome, Instant::now());
    reply
}

async fn upload<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &mut Body,
    go: bool,
    address: IpAddr,
    shared: &Shared,
) -> Reply {
    // No accepted offer from this address: not one byte of the body is read.
    let Some(turn) = shared.gate.begin_upload(address, Instant::now()) else {
        return Reply::status(403);
    };
    let result = receive(conn, body, go, &turn.files, shared).await;
    drop(turn);
    match result {
        Ok(files) => {
            let _ = shared.events.send(Event::Saved { address, files }).await;
            Reply {
                close: true,
                ..Reply::status(200)
            }
        }
        Err(error) => {
            let _ = shared.events.send(Event::Failed { address, error }).await;
            let status = match error {
                UploadError::TooBig => 413,
                UploadError::Stalled | UploadError::TooLong => 408,
                UploadError::Disk(_) => 500,
                _ => 400,
            };
            Reply {
                close: true,
                ..Reply::status(status)
            }
        }
    }
}

/// Feeds the body to the unpacker as it arrives and returns what was saved.
async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &mut Body,
    go: bool,
    announced: &[crate::OfferedFile],
    shared: &Shared,
) -> Result<Vec<SavedFile>, UploadError> {
    let limits = &shared.limits;
    match *body {
        Body::Done => return Err(UploadError::Empty),
        Body::Length(n) if n > limits.max_upload_bytes => return Err(UploadError::TooBig),
        _ => {}
    }
    if go {
        conn.go_ahead().await.map_err(|_| UploadError::Connection)?;
    }

    // A few pieces of 64 KiB at most wait here: a slow disk slows the
    // sender down, it does not fill memory.
    let (tx, rx) = mpsc::channel::<Result<Vec<u8>, UploadError>>(8);
    let job = {
        let (announced, dest, limits) = (announced.to_vec(), shared.dest.clone(), limits.clone());
        tokio::task::spawn_blocking(move || {
            unpack(ChannelReader::new(rx), &announced, &dest, &limits)
        })
    };

    let started = Instant::now();
    let mut packed = 0u64;
    let fed: Result<(), UploadError> = loop {
        let Some(left) = limits.upload_time.checked_sub(started.elapsed()) else {
            break Err(UploadError::TooLong);
        };
        match timeout(left.min(limits.stall_time), conn.body_chunk(body)).await {
            Err(_) if left < limits.stall_time => break Err(UploadError::TooLong),
            Err(_) => break Err(UploadError::Stalled),
            Ok(Err(_)) => break Err(UploadError::Connection),
            Ok(Ok(None)) => break Ok(()),
            Ok(Ok(Some(piece))) => {
                packed += piece.len() as u64;
                if packed > limits.max_upload_bytes {
                    break Err(UploadError::TooBig);
                }
                // The unpacker stopped: its result says why.
                if tx.send(Ok(piece)).await.is_err() {
                    break Ok(());
                }
            }
        }
    };
    // A body that did not end well must not be taken for a whole archive.
    if let Err(e) = fed {
        let _ = tx.send(Err(e)).await;
    }
    drop(tx);
    let unpacked = job
        .await
        .unwrap_or(Err(UploadError::Disk(io::ErrorKind::Other)));
    match (unpacked, fed) {
        (Ok(saved), _) => Ok(saved),
        (Err(_), Err(e)) => Err(e),
        (Err(e), Ok(())) => Err(e),
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;

    /// A log line made with `{:?}` holds no address and no path.
    #[test]
    fn debug_output_holds_no_address_and_no_path() {
        let address: IpAddr = "fe80::1234:5678".parse().unwrap();
        let saved = Event::Saved {
            address,
            files: vec![SavedFile {
                path: PathBuf::from("/Users/ann/Downloads/secret-plan.pdf"),
                bytes: 5,
            }],
        };
        let failed = Event::Failed {
            address,
            error: UploadError::Bomb,
        };
        let note = RequestNote {
            address,
            request: Request::Ask,
            status: 200,
        };
        for text in [
            format!("{saved:?}"),
            format!("{failed:?}"),
            format!("{note:?}"),
        ] {
            assert!(!text.contains("fe80") && !text.contains("5678"), "{text}");
            assert!(!text.contains("secret") && !text.contains("ann"), "{text}");
        }
        assert_eq!(format!("{saved:?}"), "Saved { files: 1 }");
        assert_eq!(format!("{failed:?}"), "Failed { error: Bomb }");
        assert_eq!(
            format!("{note:?}"),
            "RequestNote { request: Ask, status: 200 }"
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// The kernel takes the option and reads it back as set. This does not
    /// show that it means "receive on AWDL": only a run with a device can.
    #[tokio::test]
    async fn the_awdl_socket_option_is_accepted_by_this_kernel() {
        use std::os::fd::AsRawFd;
        let socket = TcpSocket::new_v6().unwrap();
        allow_awdl(&socket).unwrap();
        let mut value: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: an open socket, and pointers to a live value and its size.
        let rc = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                0x1104,
                (&raw mut value).cast(),
                &raw mut len,
            )
        };
        assert_eq!(rc, 0);
        assert_ne!(value, 0);
    }
}
