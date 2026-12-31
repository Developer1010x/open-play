//! WebSocket signaling transport for the OpenPlay protocol.
//!
//! The receiver hosts [`SignalingServer`] and the sender uses
//! [`SignalingClient`]. Both exchange
//! [`SignalingMessage`](openplay_protocol::SignalingMessage) values over TLS, and
//! the caller gives them the rustls configuration.
//!
//! The server is hosted from the `net` module of `openplay-receiver`, and the
//! sender connects to it from the `casting` module of `openplay-sender`.
//!
//! Both ends can also use a stream which is already connected, such as a pipe
//! through a relay: [`SignalingServer::stream_feed`] and
//! [`SignalingClient::connect_over`]. TLS and everything inside it stay the same.

mod client;
mod server;

pub use client::SignalingClient;
pub use server::{ConnectionHandle, ConnectionId, IncomingMessage, SignalingServer, StreamFeed};

use thiserror::Error;

/// Maximum signaling frame size accepted from a peer, by server and client alike.
///
/// The biggest genuine message is an SDP offer, a few KB at most. Tungstenite's
/// default limit is 64 MiB, which a peer can use to make us allocate that much,
/// twice over, since serde parses the text into owned `String` fields in addition
/// to the raw buffer. A receiver is not trusted just because we dialled it, so the
/// sender uses the same limit.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// What can fail on a signaling connection, or when the server binds.
#[derive(Error, Debug)]
pub enum SignalingError {
    #[error("Connection failed: {0}")]
    Connection(String),

    /// The other end took the connection and closed it before the handshake
    /// was over. A receiver does this when it refuses a connection, and a
    /// closed socket does not say why.
    #[error("Connection closed before it began: {0}")]
    ClosedEarly(String),

    #[error("TLS error: {0}")]
    Tls(String),

    #[error("WebSocket error: {0}")]
    WebSocket(String),

    #[error("Message error: {0}")]
    Message(String),

    #[error("Server bind error: {0}")]
    Bind(String),

    #[error("Timeout")]
    Timeout,
}
