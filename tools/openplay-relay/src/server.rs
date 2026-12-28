//! Sockets: accepting them, finding out what they want, and refusing them.

use crate::pipe::{self, Budget, Connected, Socket};
use crate::state::{Lookup, Shared, Slot, Source, State, Stats, Use};
use crate::RelayConfig;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use openplay_reach::message::{
    web_socket_config, ConnectRequest, Refusal, RelayMessage, CONNECT_PATH, PARK_PATH,
};
use openplay_reach::ReachId;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{interval, sleep_until, timeout, timeout_at, Instant};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderMap, StatusCode};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

/// Wait time after an `accept` error. With too many open files the error comes again
/// at once, and trying without a pause uses a full core.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// Time for the connections to close when the relay stops.
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);

/// Bytes a parked receiver may send. It has nothing to say but pongs.
const PARKED_BUDGET: u64 = 64 * 1024;

/// How a parked receiver's task gets the sender's connection.
type Notify = oneshot::Sender<Sender>;

/// What is counted for one connection, given back when it ends.
type Slots = Vec<Slot<Notify>>;

/// A sender which gave the right ID.
pub(crate) struct Sender {
    socket: Socket,
    slots: Slots,
}

/// What all connections share.
pub(crate) struct Relay {
    pub(crate) config: RelayConfig,
    pub(crate) shared: Arc<Shared<Notify>>,
    tls: Option<TlsAcceptor>,
    stop: watch::Receiver<bool>,
}

impl Relay {
    /// Returns when the relay is about to stop.
    pub(crate) async fn stopping(&self) {
        // An error means the server is gone, which is the same thing.
        let _ = self.stop.clone().wait_for(|stop| *stop).await;
    }
}

/// Reads the counters of a relay while it runs.
#[derive(Clone)]
pub struct RelayHandle(Arc<Shared<Notify>>);

impl RelayHandle {
    /// The relay's counters at this moment.
    pub fn stats(&self) -> Stats {
        self.0.lock().stats()
    }
}

/// A relay which is bound to its port and not yet running.
pub struct RelayServer {
    listener: TcpListener,
    relay: Arc<Relay>,
    stop: watch::Sender<bool>,
}

impl RelayServer {
    /// `tls` is the certificate shown to clients. Without it the relay speaks plain
    /// WebSocket, which is only for tests and for running behind a reverse proxy.
    pub async fn bind(
        addr: SocketAddr,
        tls: Option<Arc<rustls::ServerConfig>>,
        config: RelayConfig,
    ) -> Result<Self> {
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("Cannot listen on {addr}"))?;
        let (stop, stopped) = watch::channel(false);
        let relay = Relay {
            shared: Shared::new(State::new(config.clone())),
            config,
            tls: tls.map(TlsAcceptor::from),
            stop: stopped,
        };
        Ok(Self {
            listener,
            relay: Arc::new(relay),
            stop,
        })
    }

    /// The address actually bound, which tells the port if 0 was asked.
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// A handle that reads the counters while the relay runs.
    pub fn handle(&self) -> RelayHandle {
        RelayHandle(Arc::clone(&self.relay.shared))
    }

    /// Serves until `stop` completes, then closes all connections. This ends the
    /// casts which were started through this relay.
    pub async fn run(self, stop: impl Future<Output = ()>) {
        let relay = self.relay;
        let mut tasks = JoinSet::new();
        let mut sweep = interval(SWEEP_INTERVAL);
        let mut stats = interval(relay.config.stats_interval);
        info!(tls = relay.tls.is_some(), "Relay started");

        tokio::pin!(stop);
        loop {
            let accepted = tokio::select! {
                () = &mut stop => break,
                Some(ended) = tasks.join_next() => {
                    if ended.is_err() {
                        warn!("A connection task panicked");
                    }
                    continue;
                }
                _ = sweep.tick() => {
                    relay.shared.lock().sweep(std::time::Instant::now());
                    continue;
                }
                _ = stats.tick() => {
                    log_counters(&relay);
                    continue;
                }
                accepted = self.listener.accept() => accepted,
            };
            match accepted {
                Ok((tcp, peer)) => {
                    // Refuse, do not queue: the socket is simply dropped.
                    if let Some((source, slots)) = admit(&relay, peer.ip()) {
                        let _ = tcp.set_nodelay(true);
                        tasks.spawn(serve(Arc::clone(&relay), tcp, source, slots));
                    }
                }
                Err(e) => {
                    warn!("Failed to accept a connection: {e}");
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                }
            }
        }

        drop(self.listener);
        let _ = self.stop.send(true);
        let _ = timeout(STOP_TIMEOUT, async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        tasks.shutdown().await;
        log_counters(&relay);
        info!("Relay stopped");
    }
}

fn log_counters(relay: &Relay) {
    let stats = relay.shared.lock().stats();
    info!(
        connections = stats.connections,
        parked = stats.parked,
        pipes = stats.pipes,
        paired = stats.paired,
        refused = stats.refused,
        wrong_ids = stats.wrong_ids,
        guessing_alarms = stats.guessing_alarms,
        bytes = stats.bytes,
        "Counters"
    );
}

/// Decides on a new socket before any work is done for it. The source is `None` if
/// the socket is from a trusted proxy, which will tell it in a header.
fn admit(relay: &Relay, peer: IpAddr) -> Option<(Option<Source>, Slots)> {
    let shared = &relay.shared;
    let proxies = &relay.config.trusted_proxies;
    let connection = shared.take(Use::Connection)?;
    if proxies.is_empty() {
        let source = Source::from(peer);
        let from = shared.take(Use::From(source))?;
        return Some((Some(source), vec![connection, from]));
    }
    if proxies
        .iter()
        .any(|p| p.to_canonical() == peer.to_canonical())
    {
        return Some((None, vec![connection]));
    }
    shared.lock().count_refusal();
    None
}

#[derive(Clone, Copy)]
enum Route {
    Park,
    Connect,
}

/// One connection, from its first byte to its end.
async fn serve(relay: Arc<Relay>, tcp: TcpStream, source: Option<Source>, slots: Slots) {
    let deadline = Instant::now() + relay.config.handshake_timeout;
    let upgraded = timeout_at(deadline, upgrade(&relay, tcp, source, slots)).await;
    let Ok(Some((socket, route, source, slots))) = upgraded else {
        return;
    };
    match route {
        Route::Park => park(&relay, socket, source, slots).await,
        Route::Connect => connect(&relay, socket, source, slots, deadline).await,
    }
}

/// TLS if we have a certificate, then the WebSocket upgrade.
async fn upgrade(
    relay: &Relay,
    tcp: TcpStream,
    mut source: Option<Source>,
    mut slots: Slots,
) -> Option<(Socket, Route, Source, Slots)> {
    let stream: Box<dyn Connected> = match &relay.tls {
        Some(tls) => Box::new(tls.accept(tcp).await.ok()?),
        None => Box::new(tcp),
    };

    let mut route = None;
    #[allow(clippy::result_large_err)] // the type is fixed by tungstenite
    let check = |request: &Request, response: Response| {
        route = match request.uri().path() {
            PARK_PATH => Some(Route::Park),
            CONNECT_PATH => Some(Route::Connect),
            _ => return Err(http_error(StatusCode::NOT_FOUND)),
        };
        // Only a browser sends an Origin. A web page could otherwise use its visitors'
        // browsers, and their addresses, to guess IDs or to fill this relay.
        if request.headers().contains_key("origin") {
            relay.shared.lock().count_refusal();
            return Err(http_error(StatusCode::FORBIDDEN));
        }
        if source.is_none() {
            let Some(client) = forwarded_for(request.headers()) else {
                relay.shared.lock().count_refusal();
                return Err(http_error(StatusCode::BAD_REQUEST));
            };
            let client = Source::from(client);
            let Some(from) = relay.shared.take(Use::From(client)) else {
                return Err(http_error(StatusCode::TOO_MANY_REQUESTS));
            };
            slots.push(from);
            source = Some(client);
        }
        Ok(response)
    };
    let config = web_socket_config(relay.config.max_frame_bytes);
    let socket = tokio_tungstenite::accept_hdr_async_with_config(stream, check, Some(config))
        .await
        .ok()?;
    Some((socket, route?, source?, slots))
}

fn http_error(status: StatusCode) -> ErrorResponse {
    let mut response = ErrorResponse::new(None);
    *response.status_mut() = status;
    response
}

/// The client address a trusted proxy reports: the last one in the last
/// `X-Forwarded-For`. The proxy put it there itself. Everything before it came
/// from the client, who can write there what he wants.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all("x-forwarded-for").iter().next_back()?;
    last.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()
}

/// Removes the ID when the receiver goes away, however that happens.
struct Registration<'a> {
    relay: &'a Relay,
    id: ReachId,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.relay.shared.lock().unpark(&self.id);
    }
}

/// A receiver: gives it an ID and waits for the sender, then runs the pipe.
async fn park(relay: &Relay, mut socket: Socket, source: Source, slots: Slots) {
    let config = &relay.config;
    let Some(parked) = relay.shared.take(Use::Parked(source)) else {
        return refuse(relay, socket, Refusal::Busy, Instant::now()).await;
    };

    let (notify, mut sender) = oneshot::channel();
    let now = Instant::now();
    let id = relay.shared.lock().park(notify, now.into_std());
    let registration = Registration { relay, id };
    debug!(id = ?registration.id, "Receiver parked");
    let hello = RelayMessage::Parked {
        id: registration.id.to_text(),
        ttl_secs: config.id_ttl.as_secs(),
    };
    if !say(relay, &mut socket, &hello).await {
        return;
    }

    let budget = Budget::new(PARKED_BUDGET);
    let expires = now + config.id_ttl;
    let mut heard = now;
    let mut ping = interval(config.ping_interval);
    let sender = loop {
        tokio::select! {
            sender = &mut sender => match sender {
                Ok(sender) => break sender,
                Err(_) => return,
            },
            () = sleep_until(expires) => {
                debug!(id = ?registration.id, "ID expired");
                drop(registration);
                say(relay, &mut socket, &RelayMessage::Error(Refusal::Expired)).await;
                return pipe::close(socket).await;
            }
            () = sleep_until(heard + config.idle_timeout) => return,
            () = relay.stopping() => return pipe::close(socket).await,
            _ = ping.tick() => {
                let sent = timeout(config.stall_timeout, socket.send(Message::Ping(Vec::new())));
                if !matches!(sent.await, Ok(Ok(()))) {
                    return;
                }
            }
            frame = socket.next() => match frame {
                Some(Ok(frame @ (Message::Ping(_) | Message::Pong(_)))) if budget.pay(&frame) => {
                    heard = Instant::now();
                }
                _ => return,
            },
        }
    };

    debug!(id = ?registration.id, "Paired");
    drop(registration);
    drop(parked);
    let Sender {
        socket: mut other,
        slots: other_slots,
    } = sender;
    let paired = RelayMessage::Paired(true);
    if say(relay, &mut socket, &paired).await && say(relay, &mut other, &paired).await {
        pipe::run(relay, socket, other).await;
    }
    drop((slots, other_slots));
}

/// A sender: reads its ID and hands the connection over to the receiver's task.
async fn connect(
    relay: &Relay,
    mut socket: Socket,
    source: Source,
    mut slots: Slots,
    deadline: Instant,
) {
    let id = loop {
        match timeout_at(deadline, socket.next()).await {
            Ok(Some(Ok(Message::Text(json)))) => break ConnectRequest::parse(&json),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
            Ok(Some(Ok(Message::Binary(_)))) => break None,
            _ => return,
        }
    };
    let asked = Instant::now();

    // Not in the `match`, which would keep the state locked.
    let answer = relay.shared.lock().connect(id, source, asked.into_std());
    let refusal = match answer {
        Lookup::Found(notify) => {
            slots.push(relay.shared.slot(Use::Pipe(source)));
            match notify.send(Sender { socket, slots }) {
                Ok(()) => return,
                // The receiver left in this very moment.
                Err(sender) => {
                    (socket, slots) = (sender.socket, sender.slots);
                    Refusal::No
                }
            }
        }
        Lookup::No => Refusal::No,
        Lookup::Busy => Refusal::Busy,
    };
    refuse(relay, socket, refusal, asked).await;
    drop(slots);
}

/// Says no, always the same time after the request, so that the time tells nothing.
async fn refuse(relay: &Relay, mut socket: Socket, refusal: Refusal, asked: Instant) {
    sleep_until(asked + relay.config.refusal_delay).await;
    say(relay, &mut socket, &RelayMessage::Error(refusal)).await;
    pipe::close(socket).await;
}

/// Sends a control message. `false` if the connection is broken or stuck.
async fn say(relay: &Relay, socket: &mut Socket, message: &RelayMessage) -> bool {
    let Ok(json) = serde_json::to_string(message) else {
        return false;
    };
    let sent = timeout(relay.config.stall_timeout, socket.send(Message::Text(json))).await;
    matches!(sent, Ok(Ok(())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_address_the_proxy_added_is_read() {
        let read = |lines: &[&str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append("x-forwarded-for", line.parse().unwrap());
            }
            forwarded_for(&headers).map(|ip| ip.to_string())
        };
        assert_eq!(read(&["192.0.2.7"]).as_deref(), Some("192.0.2.7"));
        assert_eq!(read(&["1.1.1.1, 192.0.2.7"]).as_deref(), Some("192.0.2.7"));
        assert_eq!(
            read(&["1.1.1.1", "2.2.2.2,2001:db8::7"]).as_deref(),
            Some("2001:db8::7")
        );
        for bad in [&[][..], &[""], &["192.0.2.7,"], &["192.0.2.7, unknown"]] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
    }
}
