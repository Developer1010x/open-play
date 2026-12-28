//! `SignalingServer`: the receiver's end of signaling. A TLS WebSocket server
//! with connection limits, handshake and idle timeouts, keepalive pings and a
//! message rate limit per connection. `StreamFeed` hands it streams it did not
//! accept itself.
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use openplay_protocol::SignalingMessage;
use rustls::ServerConfig;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};

use crate::{SignalingError, MAX_MESSAGE_BYTES};

/// Connections the system may hold before we accept them. The same as tokio's.
const LISTEN_BACKLOG: i32 = 1024;

/// Time allowed for a peer to finish TLS and the WebSocket upgrade.
///
/// Without this, a peer which opens a socket and sends one byte holds a task, a
/// file descriptor and a TLS buffer forever.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long an established connection can be silent before we close it.
///
/// "Silent" means it does not even reply to [`KEEPALIVE_INTERVAL`] pings. So this
/// removes peers which have vanished, not peers which have nothing to say.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// How often we ping a connected sender.
///
/// Signaling is quiet once media is flowing, and also while a consent prompt is
/// waiting for someone. Without a ping, [`IDLE_TIMEOUT`] treated both as a dead
/// peer and ended every good cast after two minutes. We use a WebSocket ping
/// because all clients reply to it automatically, including senders built before
/// this was added.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// Maximum concurrent connections, new ones are refused after this.
///
/// A receiver has only one screen, so this just needs to cover a few senders
/// browsing at the same time.
const MAX_CONNECTIONS: usize = 16;

/// Maximum concurrent connections from one source address.
///
/// Without it, one host which opens 16 silent sockets locks every other sender out.
const MAX_CONNECTIONS_PER_IP: usize = 3;

/// How many of the connections may come through a [`StreamFeed`].
///
/// The per-address limit cannot hold those back, because each gets an address of
/// its own. This keeps slots free for senders on the network, whatever the feed does.
const MAX_FED_CONNECTIONS: usize = 8;

/// A connection which has not sent a valid `SessionRequest` this long after the
/// WebSocket upgrade is closed. A real sender asks at once.
const HELLO_DEADLINE: Duration = Duration::from_secs(15);

/// Messages per second one connection may send. A real sender uses a handful, the
/// trickle of ICE candidates at the start being the busiest moment. More than this
/// would only fill the queue which all connections share.
const MAX_MESSAGES_PER_SECOND: u32 = 50;

/// Wait time after an `accept` error before trying again.
///
/// With `EMFILE` the error comes again immediately. Retrying without a pause uses
/// a full core and floods the log as long as the condition continues.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How long we wait for the sender to close too, after we have closed.
///
/// A sender replies in one round trip. One which does not must give its connection
/// slot back soon.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Identifies one sender connection as long as that connection lives.
///
/// Session state (pairing, an accepted cast, a peer connection) belongs to a
/// connection and not to the receiver as a whole. Without an id the receiver
/// cannot tell two senders apart, and then any peer on the network could end
/// another peer's session or relabel it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(u64);

impl ConnectionId {
    /// Creates an id with a given value.
    ///
    /// Normally only the accept loop gives out ids. So a test in a dependent crate
    /// could not tell two connections apart without opening two real sockets. Such
    /// tests are needed for the session ownership rules, so we expose this
    /// constructor. Not part of the supported API.
    #[doc(hidden)]
    pub fn for_test(value: u64) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "conn-{}", self.0)
    }
}

/// Sends messages back to one connected sender.
///
/// [`Self::send`] is non-blocking on purpose. The receiver drives all connections
/// from one loop. If it waited on a full reply queue there, one peer which stops
/// reading its socket would freeze signaling for all other peers, permanently,
/// and it costs that peer only a few KB.
#[derive(Debug, Clone)]
pub struct ConnectionHandle {
    id: ConnectionId,
    tx: mpsc::Sender<SignalingMessage>,
    close: Arc<CloseSignal>,
}

/// Asks the connection task to flush what is queued and then close.
#[derive(Debug, Default)]
struct CloseSignal {
    requested: AtomicBool,
    wake: Notify,
}

impl ConnectionHandle {
    /// The connection this handle writes to.
    pub fn id(&self) -> ConnectionId {
        self.id
    }

    /// Queues a message. Returns `false` if the peer is gone or too far behind.
    ///
    /// A sender which cannot keep up with a queue of control messages is either
    /// broken or hostile. Dropping its message is correct in both cases.
    pub fn send(&self, message: SignalingMessage) -> bool {
        match self.tx.try_send(message) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                warn!(connection = %self.id, "Reply queue full — dropping message");
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                debug!(connection = %self.id, "Reply channel closed");
                false
            }
        }
    }

    /// Closes the connection once the messages already queued are sent.
    ///
    /// Without this a peer which is finished with (rejected, ended) can keep the
    /// socket open by answering pings, and holds one of the connection slots.
    pub fn close(&self) {
        self.close.requested.store(true, Ordering::SeqCst);
        // `notify_one` stores a permit, so a close before the task waits is not lost.
        self.close.wake.notify_one();
    }

    /// Whether [`Self::close`] was called. Not part of the supported API.
    #[doc(hidden)]
    pub fn close_requested(&self) -> bool {
        self.close.requested.load(Ordering::SeqCst)
    }

    /// Whether the peer is still connected.
    pub fn is_connected(&self) -> bool {
        !self.tx.is_closed()
    }

    /// Creates a handle over a plain channel instead of a socket, and returns the
    /// receiving end also, so that a test can check what was replied.
    ///
    /// If the returned receiver is dropped, the handle reports itself as
    /// disconnected. Tests use this to simulate a sender going away. Not part of the
    /// supported API.
    #[doc(hidden)]
    pub fn for_test(id: ConnectionId, capacity: usize) -> (Self, mpsc::Receiver<SignalingMessage>) {
        let (tx, rx) = mpsc::channel(capacity);
        let close = Arc::new(CloseSignal::default());
        (Self { id, tx, close }, rx)
    }
}

/// One message from one sender, along with all that is needed to reply.
#[derive(Debug)]
pub struct IncomingMessage {
    pub message: SignalingMessage,
    /// Reply channel of the connection which sent it. Clone and keep it, to send the
    /// SDP answer or trickle ICE later.
    pub reply: ConnectionHandle,
    pub connection: ConnectionId,
    /// For a connection from a [`StreamFeed`], an address of its own which no real
    /// peer has. Use it to tell connections apart, never to decide where one came
    /// from: that is [`Self::via_feed`].
    pub peer: SocketAddr,
    /// The connection came through a [`StreamFeed`] (for the receiver: a relay), not
    /// from the TCP listener.
    pub via_feed: bool,
}

/// What the server needs from a connection. TCP sockets and relay pipes both have it.
trait ByteStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> ByteStream for T {}

/// Gives a running [`SignalingServer`] connections it did not accept itself, such
/// as a pipe through a relay. Made by [`SignalingServer::stream_feed`].
///
/// They get the same TLS, limits and timers as a TCP connection.
#[derive(Clone)]
pub struct StreamFeed {
    tx: mpsc::Sender<Box<dyn ByteStream>>,
}

impl StreamFeed {
    /// Hands over a connected stream, on which the peer speaks first (TLS client).
    ///
    /// Fails if the server has stopped or is too far behind, and the stream is then
    /// dropped. `Ok` means handed over, not served: like a TCP connection, it is
    /// closed without a word when the server is at its limits.
    pub fn offer<S>(&self, stream: S) -> Result<(), SignalingError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.tx.try_send(Box::new(stream)).map_err(|e| {
            SignalingError::Connection(match e {
                mpsc::error::TrySendError::Full(_) => "The server is busy".to_string(),
                mpsc::error::TrySendError::Closed(_) => "The server has stopped".to_string(),
            })
        })
    }

    /// A feed with no server behind it: every `offer` fails with "The server has
    /// stopped". For tests of code that holds a feed but never uses it. Not part
    /// of the supported API.
    #[doc(hidden)]
    pub fn unconnected_for_test() -> Self {
        let (tx, _) = mpsc::channel(1);
        Self { tx }
    }
}

/// The address we show for a connection from a [`StreamFeed`].
///
/// All pipes of a relay come from the relay's address. If we reported that one, a
/// single refused sender would put the cooldown and the per-address limit on every
/// other sender behind the relay. So each connection gets its own address, in
/// 100::/64. That block is reserved for discarding (RFC 6666), no real peer uses it.
fn fed_peer(id: ConnectionId) -> SocketAddr {
    let ip = u128::from(Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 0)) | u128::from(id.0);
    SocketAddr::from((Ipv6Addr::from(ip), 0))
}

/// Whether `peer` is in the block of [`fed_peer`]. A host on the network can take
/// such an address too, so it is refused: else it would share the counting of
/// relayed connections.
fn in_fed_block(peer: &SocketAddr) -> bool {
    matches!(peer.ip(), IpAddr::V6(ip) if ip.segments()[..4] == [0x100, 0, 0, 0])
}

/// WebSocket signaling server embedded in the receiver.
///
/// Accepts incoming TLS WebSocket connections from senders.
pub struct SignalingServer {
    listener: TcpListener,
    tls_config: Arc<ServerConfig>,
    keepalive_interval: Duration,
    idle_timeout: Duration,
    hello_deadline: Duration,
    max_connections: usize,
    max_per_ip: usize,
    feed: Option<mpsc::Receiver<Box<dyn ByteStream>>>,
}

impl SignalingServer {
    /// We bind here and not inside [`Self::run`], so that the caller knows about a
    /// port clash before telling the user that the receiver has started. It can also
    /// read the real port when it asked for port 0.
    pub async fn bind(addr: SocketAddr, tls_config: Arc<ServerConfig>) -> Result<Self> {
        let listener = listen(addr)
            .map_err(|e| SignalingError::Bind(format!("Failed to bind {addr}: {e}")))?;

        Ok(Self {
            listener,
            tls_config,
            keepalive_interval: KEEPALIVE_INTERVAL,
            idle_timeout: IDLE_TIMEOUT,
            hello_deadline: HELLO_DEADLINE,
            max_connections: MAX_CONNECTIONS,
            max_per_ip: MAX_CONNECTIONS_PER_IP,
            feed: None,
        })
    }

    /// Opens a second way in, for streams which are already connected.
    ///
    /// Clone the result if more than one is needed: a second call replaces the first
    /// feed. The TCP listener works as before.
    pub fn stream_feed(&mut self) -> StreamFeed {
        let (tx, rx) = mpsc::channel(MAX_FED_CONNECTIONS);
        self.feed = Some(rx);
        StreamFeed { tx }
    }

    /// Makes the keepalive and idle timers shorter, so that a test does not take
    /// minutes. Not part of the supported API.
    #[doc(hidden)]
    pub fn with_timers_for_test(mut self, keepalive: Duration, idle: Duration) -> Self {
        self.keepalive_interval = keepalive;
        self.idle_timeout = idle;
        self
    }

    /// Makes the deadline for a first `SessionRequest` shorter. Not part of the
    /// supported API.
    #[doc(hidden)]
    pub fn with_hello_deadline_for_test(mut self, deadline: Duration) -> Self {
        self.hello_deadline = deadline;
        self
    }

    /// Changes the connection limits, so that a test need not open 16 sockets from
    /// distinct addresses. Not part of the supported API.
    #[doc(hidden)]
    pub fn with_limits_for_test(mut self, total: usize, per_ip: usize) -> Self {
        self.max_connections = total;
        self.max_per_ip = per_ip;
        self
    }

    /// The address actually bound. It differs from the requested one if port 0 was
    /// asked.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.listener.local_addr().ok()
    }

    /// Starts the server and sends incoming messages to `incoming_tx`.
    ///
    /// Returns when `incoming_tx` is closed, so the caller shuts down the server by
    /// dropping the receiving half.
    pub async fn run(self, incoming_tx: mpsc::Sender<IncomingMessage>) -> Result<()> {
        let listener = self.listener;
        let mut feed = self.feed;
        let (keepalive_interval, idle_timeout) = (self.keepalive_interval, self.idle_timeout);
        let local_addr = listener
            .local_addr()
            .map_err(|e| SignalingError::Bind(format!("Bound socket has no address: {e}")))?;
        info!(addr = %local_addr, "Signaling server listening");

        let tls_acceptor = tokio_rustls::TlsAcceptor::from(self.tls_config.clone());
        let connections = Arc::new(Semaphore::new(self.max_connections));
        let fed_connections = Arc::new(Semaphore::new(MAX_FED_CONNECTIONS));
        let per_ip: Arc<Mutex<HashMap<IpAddr, usize>>> = Arc::default();
        let (hello_deadline, max_per_ip) = (self.hello_deadline, self.max_per_ip);
        let next_id = Arc::new(AtomicU64::new(1));

        loop {
            let next_fed = async {
                match feed.as_mut() {
                    Some(feed) => feed.recv().await,
                    None => None,
                }
            };
            let accepted = tokio::select! {
                // A closed receiving half means shut down. Stop accepting, instead of doing TLS
                // handshakes for peers whose messages have nowhere to go.
                _ = incoming_tx.closed() => {
                    info!("Incoming channel closed — signaling server stopping");
                    return Ok(());
                }
                // No feed, or all its handles dropped: this branch is then off.
                Some(stream) = next_fed => Ok((stream, None)),
                accepted = listener.accept() => accepted
                    .map(|(stream, peer)| (Box::new(stream) as Box<dyn ByteStream>, Some(peer))),
            };

            let (stream, tcp_peer) = match accepted {
                Ok(conn) => conn,
                Err(e) => {
                    warn!("Failed to accept TCP connection: {e}");
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                    continue;
                }
            };
            if tcp_peer.as_ref().is_some_and(in_fed_block) {
                warn!("A connection from the address block of relayed ones — refusing");
                continue;
            }
            let id = ConnectionId(next_id.fetch_add(1, Ordering::Relaxed));
            let peer_addr = tcp_peer.unwrap_or_else(|| fed_peer(id));
            let via_feed = tcp_peer.is_none();

            // Refuse, do not queue. An unlimited backlog of half-open connections is the
            // cheapest denial of service against a receiver.
            let Ok(permit) = Arc::clone(&connections).try_acquire_owned() else {
                warn!(peer = %peer_addr, "Connection limit reached — refusing");
                drop(stream);
                continue;
            };

            let fed_permit = match tcp_peer {
                Some(_) => None,
                None => match Arc::clone(&fed_connections).try_acquire_owned() {
                    Ok(permit) => Some(permit),
                    Err(_) => {
                        warn!(peer = %peer_addr, "Too many relayed connections — refusing");
                        continue;
                    }
                },
            };

            // The guard gives the slot back when dropped, so every exit path of the
            // task releases it. Keyed by IP only, the port differs for each socket.
            let Some(ip_slot) = IpSlot::take(&per_ip, peer_addr.ip(), max_per_ip) else {
                warn!(peer = %peer_addr, "Too many connections from this address — refusing");
                drop(stream);
                continue;
            };

            info!(peer = %peer_addr, connection = %id, "Incoming connection");

            let tls_acceptor = tls_acceptor.clone();
            let incoming_tx = incoming_tx.clone();

            tokio::spawn(async move {
                // The permit is released when this task ends, in whatever way it ends.
                let _permits = (permit, fed_permit);
                let _ip_slot = ip_slot;
                serve_connection(
                    tls_acceptor,
                    stream,
                    peer_addr,
                    via_feed,
                    id,
                    incoming_tx,
                    keepalive_interval,
                    idle_timeout,
                    hello_deadline,
                )
                .await;
            });
        }
    }
}

/// Opens the listening socket. `TcpListener::bind` cannot be used for `[::]`: it
/// leaves `IPV6_V6ONLY` at the system default, which is off on Linux but on for
/// Windows, where the receiver then refused every IPv4 sender.
fn listen(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    // As tokio does. On Windows this option means something else: it would let
    // another program take over our port.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(LISTEN_BACKLOG)?;
    TcpListener::from_std(socket.into())
}

/// One of the connection slots of a source address, given back on drop.
struct IpSlot {
    table: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl IpSlot {
    /// Takes a slot, or gives `None` when `ip` already has `max` connections.
    fn take(table: &Arc<Mutex<HashMap<IpAddr, usize>>>, ip: IpAddr, max: usize) -> Option<Self> {
        let mut map = table.lock().ok()?;
        let count = map.entry(ip).or_insert(0);
        if *count >= max {
            return None;
        }
        *count += 1;
        Some(Self {
            table: Arc::clone(table),
            ip,
        })
    }
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        if let Ok(mut map) = self.table.lock() {
            if let Some(count) = map.get_mut(&self.ip) {
                *count -= 1;
                // Remove empty entries so the table stays as small as the live set.
                if *count == 0 {
                    map.remove(&self.ip);
                }
            }
        }
    }
}

/// Handles one accepted connection till it ends.
#[allow(clippy::too_many_arguments)]
async fn serve_connection(
    tls_acceptor: tokio_rustls::TlsAcceptor,
    stream: Box<dyn ByteStream>,
    peer_addr: SocketAddr,
    via_feed: bool,
    id: ConnectionId,
    incoming_tx: mpsc::Sender<IncomingMessage>,
    keepalive_interval: Duration,
    idle_timeout: Duration,
    hello_deadline: Duration,
) {
    let tls_stream =
        match tokio::time::timeout(HANDSHAKE_TIMEOUT, tls_acceptor.accept(stream)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => {
                warn!(peer = %peer_addr, "TLS handshake failed: {e}");
                return;
            }
            Err(_) => {
                warn!(peer = %peer_addr, "TLS handshake timed out");
                return;
            }
        };

    let ws_config = WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..Default::default()
    };

    let ws_stream = match tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        tokio_tungstenite::accept_async_with_config(tls_stream, Some(ws_config)),
    )
    .await
    {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => {
            warn!(peer = %peer_addr, "WebSocket upgrade failed: {e}");
            return;
        }
        Err(_) => {
            warn!(peer = %peer_addr, "WebSocket upgrade timed out");
            return;
        }
    };

    info!(peer = %peer_addr, connection = %id, "WebSocket connection established");

    let (response_tx, mut response_rx) = mpsc::channel::<SignalingMessage>(32);
    let close = Arc::new(CloseSignal::default());
    let handle = ConnectionHandle {
        id,
        tx: response_tx,
        close: Arc::clone(&close),
    };
    // The send task takes `close`; the read loop below looks at it too.
    let closed = Arc::clone(&close);

    let (mut ws_sink, mut ws_stream_read) = ws_stream.split();

    let mut send_task = tokio::spawn(async move {
        let mut keepalive = tokio::time::interval(keepalive_interval);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.reset(); // the first tick of an interval is otherwise immediate

        loop {
            let frame = tokio::select! {
                msg = response_rx.recv() => {
                    let Some(msg) = msg else { break };
                    match serde_json::to_string(&msg) {
                        Ok(json) => Message::Text(json),
                        Err(e) => {
                            error!("Failed to serialize message: {e}");
                            continue;
                        }
                    }
                }
                _ = keepalive.tick() => Message::Ping(Vec::new()),
                _ = close.wake.notified() => {
                    // Send what is queued (the last SessionEnd or SessionReject), then
                    // close. Our handle is still alive, so `recv` would wait, not end.
                    while let Ok(msg) = response_rx.try_recv() {
                        if let Ok(json) = serde_json::to_string(&msg) {
                            let _ = tokio::time::timeout(
                                HANDSHAKE_TIMEOUT,
                                ws_sink.send(Message::Text(json)),
                            )
                            .await;
                        }
                    }
                    let _ = ws_sink.close().await;
                    break;
                }
            };
            // A peer which has stopped reading must not block this task forever.
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, ws_sink.send(frame)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    error!(peer = %peer_addr, "Failed to send message: {e}");
                    break;
                }
                Err(_) => {
                    warn!(peer = %peer_addr, "Send timed out — closing connection");
                    break;
                }
            }
        }
    });

    // A peer which has not asked for a session by then is only holding a slot.
    // Pongs and pings do not count, only a valid `SessionRequest`.
    let hello = tokio::time::sleep(hello_deadline);
    tokio::pin!(hello);
    let mut said_hello = false;

    // Fixed one-second window of the message count.
    let mut window_start = tokio::time::Instant::now();
    let mut in_window = 0u32;

    loop {
        let next = tokio::select! {
            _ = &mut hello, if !said_hello => {
                info!(peer = %peer_addr, "No session request in time — closing");
                break;
            }
            // The send task ends when `close` was called or the socket broke.
            _ = &mut send_task => {
                // Keep reading, and ignore it, until the sender closes too. If we drop the
                // socket while the sender still sends, the connection is reset, and Windows
                // then throws away what the sender has not read yet: our last message.
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
                    while let Some(Ok(_)) = ws_stream_read.next().await {}
                })
                .await;
                break;
            }
            read = tokio::time::timeout(idle_timeout, ws_stream_read.next()) => match read {
                Ok(Some(result)) => result,
                Ok(None) => break,
                Err(_) => {
                    info!(peer = %peer_addr, "Connection idle — closing");
                    break;
                }
            },
        };

        if window_start.elapsed() >= Duration::from_secs(1) {
            window_start = tokio::time::Instant::now();
            in_window = 0;
        }
        in_window += 1;
        if in_window > MAX_MESSAGES_PER_SECOND {
            warn!(peer = %peer_addr, "Too many messages — closing");
            break;
        }

        // We have closed this connection, but the last replies may still be on their
        // way out, so the loop goes on. What the peer says now is not passed on: for
        // the receiver the connection is over.
        if closed.requested.load(Ordering::SeqCst) {
            continue;
        }

        match next {
            Ok(Message::Text(text)) => match serde_json::from_str::<SignalingMessage>(&text) {
                Ok(message) => {
                    // Reject too large or malformed content before it reaches any state machine or
                    // the UI.
                    if let Err(e) = message.validate() {
                        warn!(peer = %peer_addr, "Rejecting message: {e}");
                        continue;
                    }
                    debug!(
                        peer = %peer_addr,
                        msg_type = ?std::mem::discriminant(&message),
                        "Received message"
                    );
                    if matches!(message, SignalingMessage::SessionRequest { .. }) {
                        said_hello = true;
                    }
                    let incoming = IncomingMessage {
                        message,
                        reply: handle.clone(),
                        connection: id,
                        peer: peer_addr,
                        via_feed,
                    };
                    if incoming_tx.send(incoming).await.is_err() {
                        debug!("Incoming message channel closed");
                        break;
                    }
                }
                Err(e) => {
                    warn!(peer = %peer_addr, "Invalid message: {e}");
                }
            },
            Ok(Message::Close(_)) => {
                info!(peer = %peer_addr, "Client disconnected");
                break;
            }
            Ok(_) => {} // Ignore binary/ping/pong
            Err(e) => {
                warn!(peer = %peer_addr, "WebSocket error: {e}");
                break;
            }
        }
    }

    send_task.abort();
    info!(peer = %peer_addr, connection = %id, "Connection closed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addresses_given_to_fed_connections_are_recognised_and_distinct() {
        let (one, two) = (fed_peer(ConnectionId(1)), fed_peer(ConnectionId(2)));
        assert_ne!(one.ip(), two.ip());
        assert!(in_fed_block(&one) && in_fed_block(&two));
        for lan in ["192.0.2.1:7290", "[2001:db8::1]:7290", "[101::1]:7290"] {
            assert!(!in_fed_block(&lan.parse().unwrap()), "{lan}");
        }
        assert!(in_fed_block(&"[100::5]:7290".parse().unwrap()));
    }
}
