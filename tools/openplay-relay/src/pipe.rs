//! Copying between two paired connections, without looking at what is copied.

use crate::server::Relay;
use futures_util::{SinkExt, StreamExt};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::WebSocketStream;

/// How long the other end may take to close too, after we have closed.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Counted for each frame on top of its content, so that empty frames are not free.
/// It is the smallest header of a frame from a client.
const FRAME_HEADER: u64 = 6;

/// A TCP socket, with or without TLS on it.
pub(crate) trait Connected: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Connected for T {}

pub(crate) type Socket = WebSocketStream<Box<dyn Connected>>;

/// Bytes which may still be received.
pub(crate) struct Budget(AtomicU64);

impl Budget {
    pub(crate) fn new(bytes: u64) -> Self {
        Self(AtomicU64::new(bytes))
    }

    /// Pays for a frame. `false` when the budget does not cover it.
    pub(crate) fn pay(&self, frame: &Message) -> bool {
        let cost = frame.len() as u64 + FRAME_HEADER;
        // A compare-exchange loop: `fetch_update` is deprecated on newer Rust and its
        // replacement `try_update` is newer than the MSRV.
        let mut left = self.0.load(Ordering::Relaxed);
        loop {
            let Some(after) = left.checked_sub(cost) else {
                return false;
            };
            match self
                .0
                .compare_exchange_weak(left, after, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(now) => left = now,
            }
        }
    }
}

/// Runs a pipe until either side closes, breaks a limit, or the relay stops. Both
/// sides are closed when this returns.
pub(crate) async fn run(relay: &Relay, a: Socket, b: Socket) {
    let budget = Budget::new(relay.config.max_pipe_bytes);
    let (mut to_a, mut from_a) = a.split();
    let (mut to_b, mut from_b) = b.split();
    tokio::select! {
        () = copy(relay, &budget, &mut from_a, &mut to_b) => {}
        () = copy(relay, &budget, &mut from_b, &mut to_a) => {}
        () = relay.stopping() => {}
    }
    if let (Ok(a), Ok(b)) = (from_a.reunite(to_a), from_b.reunite(to_b)) {
        tokio::join!(close(a), close(b));
    }
}

/// Copies one direction, one frame at a time. The next frame is read only when the
/// last one is sent, so a slow receiver slows down the sender and uses no memory.
async fn copy(
    relay: &Relay,
    budget: &Budget,
    from: &mut (impl StreamExt<Item = Result<Message, Error>> + Unpin),
    to: &mut (impl SinkExt<Message> + Unpin),
) {
    // Ends on: silence, a frame over the limit, a broken or a closed connection.
    while let Ok(Some(Ok(frame))) = timeout(relay.config.idle_timeout, from.next()).await {
        if !budget.pay(&frame) {
            return;
        }
        match frame {
            Message::Binary(_) => {}
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return,
        }
        let wait = relay
            .shared
            .lock()
            .forward(frame.len() as u64, Instant::now());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let sent = timeout(relay.config.stall_timeout, to.send(frame)).await;
        if !matches!(sent, Ok(Ok(()))) {
            return;
        }
    }
}

/// Closes a connection so that what was sent last still arrives.
///
/// Reads, and ignores, until the other end closes too. Dropping a socket with
/// unread data resets it, and the other end can then lose our last message.
pub(crate) async fn close(mut socket: Socket) {
    let _ = timeout(CLOSE_TIMEOUT, async {
        if socket.close(None).await.is_ok() {
            while let Some(Ok(_)) = socket.next().await {}
        }
    })
    .await;
}
