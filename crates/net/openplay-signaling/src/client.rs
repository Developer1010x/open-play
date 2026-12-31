//! `SignalingClient`: the sender's end of signaling. A TLS WebSocket to a
//! receiver, dialled or over a stream it is given, with a handshake timeout and
//! keepalive pings.
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use openplay_protocol::SignalingMessage;
use rustls::ClientConfig;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{Connector, WebSocketStream};
use tracing::{debug, error, info, warn};
use url::Url;

use crate::{SignalingError, MAX_MESSAGE_BYTES};

/// How often we ping the receiver. Much less than its 120 s idle timeout.
const KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Time allowed for the receiver to finish TLS and the WebSocket upgrade.
///
/// Without this, a receiver which accepts the socket and then stalls will hang
/// the cast forever, with no error for the UI to show. Any peer on the LAN can do
/// this, as the sender dials whatever mDNS advertised.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The name used when there is no address to dial. TLS sends the server name
/// unencrypted, so it must say nothing about the receiver. `.invalid` never
/// resolves (RFC 2606), and nothing looks it up.
const UNNAMED_RECEIVER: &str = "wss://receiver.invalid/";

type Channels = (
    mpsc::Sender<SignalingMessage>,
    mpsc::Receiver<SignalingMessage>,
);

fn ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..Default::default()
    }
}

/// WebSocket signaling client for the sender.
///
/// Connects to a receiver's signaling server over TLS WebSocket.
pub struct SignalingClient {
    url: Url,
    tls_config: Arc<ClientConfig>,
}

/// Why the handshake did not finish. A connection that was taken and then
/// closed with nothing said is told apart from one that was never made
/// (refused, unreachable) and from a certificate that was not accepted.
fn connect_error(e: WsError) -> SignalingError {
    use std::io::ErrorKind;
    let closed_early = match &e {
        WsError::Io(io) => matches!(
            io.kind(),
            ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
        ),
        WsError::Protocol(ProtocolError::HandshakeIncomplete) => true,
        _ => false,
    };
    if closed_early {
        SignalingError::ClosedEarly(e.to_string())
    } else {
        SignalingError::Connection(format!("WebSocket connect failed: {e}"))
    }
}

impl SignalingClient {
    /// Creates a new signaling client targeting the given receiver URL.
    ///
    /// URL format: `wss://RECEIVER_IP:PORT`
    pub fn new(url: Url, tls_config: Arc<ClientConfig>) -> Self {
        Self { url, tls_config }
    }

    /// Connects to the receiver and returns channels for bidirectional messaging.
    ///
    /// Returns `(outgoing_sender, incoming_receiver)`:
    /// - Send `SignalingMessage` through `outgoing_sender` to transmit to the receiver.
    /// - Receive `SignalingMessage` from `incoming_receiver` for messages from the receiver.
    pub async fn connect(self) -> Result<Channels> {
        info!(url = %self.url, "Connecting to receiver");

        let connecting = tokio_tungstenite::connect_async_tls_with_config(
            self.url.as_str(),
            Some(ws_config()),
            false,
            Some(Connector::Rustls(self.tls_config.clone())),
        );

        let (ws_stream, _response) = match tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting).await
        {
            Ok(Ok(connected)) => connected,
            Ok(Err(e)) => return Err(connect_error(e).into()),
            Err(_) => {
                warn!(url = %self.url, "Receiver did not complete the handshake in time");
                return Err(SignalingError::Timeout.into());
            }
        };

        Ok(Self::start(ws_stream))
    }

    /// Same as [`Self::connect`], over a stream which already leads to the receiver,
    /// such as a pipe through a relay. We do not dial anything.
    ///
    /// `tls_config` decides if the receiver is trusted, exactly as for `connect`. A
    /// relay is not trusted, so use a pinned config, or the unpinned one together
    /// with the code exchange.
    pub async fn connect_over<S>(stream: S, tls_config: Arc<ClientConfig>) -> Result<Channels>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let connecting = tokio_tungstenite::client_async_tls_with_config(
            UNNAMED_RECEIVER,
            stream,
            Some(ws_config()),
            Some(Connector::Rustls(tls_config)),
        );
        match tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting).await {
            Ok(Ok((ws_stream, _response))) => Ok(Self::start(ws_stream)),
            Ok(Err(e)) => Err(connect_error(e).into()),
            Err(_) => Err(SignalingError::Timeout.into()),
        }
    }

    /// Runs a connection whose handshake is complete.
    fn start<S>(ws_stream: WebSocketStream<S>) -> Channels
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        info!("Connected to receiver");

        let (mut ws_sink, mut ws_read) = ws_stream.split();

        let (outgoing_tx, mut outgoing_rx) = mpsc::channel::<SignalingMessage>(32);
        let (incoming_tx, incoming_rx) = mpsc::channel::<SignalingMessage>(32);

        // Task: send outgoing messages on the WebSocket
        tokio::spawn(async move {
            // After ICE gathering we send nothing, and the receiver closes a connection
            // which stays silent. So we ping to keep the cast alive.
            let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
            loop {
                let message = tokio::select! {
                    msg = outgoing_rx.recv() => {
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
                };
                if let Err(e) = ws_sink.send(message).await {
                    error!("Failed to send message: {e}");
                    break;
                }
            }
            // The caller is done, so close properly. Otherwise the connection stays even
            // after the cast: the read task below still holds the socket and keeps replying
            // to the receiver's keepalive pings, so the consent prompt of a cancelled
            // request would remain on screen forever.
            let _ = ws_sink.close().await;
        });

        // Task: read incoming messages from the WebSocket
        tokio::spawn(async move {
            while let Some(result) = ws_read.next().await {
                match result {
                    Ok(Message::Text(text)) => {
                        match serde_json::from_str::<SignalingMessage>(&text) {
                            Ok(msg) => {
                                // Same check as the server does on the sender. Deserialising only shows that
                                // the JSON matches the shape. `validate` enforces the documented limits before
                                // the message reaches a state machine or the UI.
                                if let Err(e) = msg.validate() {
                                    warn!("Rejecting message from receiver: {e}");
                                    continue;
                                }
                                debug!(msg_type = ?std::mem::discriminant(&msg), "Received message");
                                if incoming_tx.send(msg).await.is_err() {
                                    debug!("Incoming channel closed");
                                    break;
                                }
                            }
                            Err(e) => {
                                warn!("Invalid message from receiver: {e}");
                            }
                        }
                    }
                    Ok(Message::Close(_)) => {
                        info!("Receiver closed connection");
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        warn!("WebSocket error: {e}");
                        break;
                    }
                }
            }
        });

        (outgoing_tx, incoming_rx)
    }
}
