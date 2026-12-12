//! HTTPS server for the browser receiver.
//!
//! A smart board or TV which cannot install an app can still open a web page. This
//! server gives that page and the WebSocket which the page uses to talk to the
//! sender, both on one port, so the browser warns about the certificate only once.
//!
//! This module only moves text. What the messages mean (Allow, code, SDP) is
//! decided by the sender, in `openplay-sender`.
//!
//! The first bytes of every connection are read here to see if it is a page
//! request or a WebSocket upgrade. For an upgrade those bytes are given back to
//! the WebSocket code through [`Replay`].

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use rustls::ServerConfig;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::SignalingError;

/// The page which the browser shows. It has no outside links, so it works on a
/// network with no internet.
const PAGE: &str = include_str!("viewer.html");

/// Largest request head we read. A real browser sends well under 4 KiB.
const MAX_HEAD_BYTES: usize = 8 * 1024;

/// Largest WebSocket message. SDP is a few KiB.
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Time for the TLS handshake and for the browser to send its request.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// A WebSocket which sends nothing, not even the reply to our ping, is dropped.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// Connections served at one time, pages and sockets together.
const MAX_CONNECTIONS: usize = 16;

/// One browser, connected over WebSocket.
///
/// Dropping it closes the socket.
pub struct WebConnection {
    pub peer: SocketAddr,
    /// Text messages to the browser.
    pub outgoing: mpsc::Sender<String>,
    /// Text messages from the browser. Ends when the browser goes away.
    pub incoming: mpsc::Receiver<String>,
}

pub struct WebServer {
    listener: TcpListener,
    tls_config: Arc<ServerConfig>,
}

impl WebServer {
    pub async fn bind(addr: SocketAddr, tls_config: Arc<ServerConfig>) -> Result<Self> {
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| SignalingError::Bind(format!("Failed to bind {addr}: {e}")))?;
        Ok(Self {
            listener,
            tls_config,
        })
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.listener.local_addr().ok()
    }

    /// Serves till `connections` is closed. Each browser which opens the
    /// WebSocket is passed on as a [`WebConnection`].
    pub async fn run(self, connections: mpsc::Sender<WebConnection>) -> Result<()> {
        let acceptor = tokio_rustls::TlsAcceptor::from(self.tls_config);
        let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));

        loop {
            let (tcp, peer) = tokio::select! {
                _ = connections.closed() => return Ok(()),
                accepted = self.listener.accept() => match accepted {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        warn!("Failed to accept a browser connection: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                },
            };
            let Ok(permit) = Arc::clone(&limit).try_acquire_owned() else {
                warn!(%peer, "Too many browser connections — refusing");
                continue;
            };

            let acceptor = acceptor.clone();
            let connections = connections.clone();
            tokio::spawn(async move {
                let _permit = permit;
                serve(acceptor, tcp, peer, connections).await;
            });
        }
    }
}

async fn serve(
    acceptor: tokio_rustls::TlsAcceptor,
    tcp: TcpStream,
    peer: SocketAddr,
    connections: mpsc::Sender<WebConnection>,
) {
    let mut tls = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
        Ok(Ok(tls)) => tls,
        // A browser which has not yet accepted our certificate drops here, and
        // that is normal.
        Ok(Err(e)) => {
            debug!(%peer, "TLS handshake failed: {e}");
            return;
        }
        Err(_) => return,
    };

    let raw = match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_head(&mut tls)).await {
        Ok(Ok(raw)) => raw,
        _ => return,
    };
    let Some(head) = Head::parse(&raw) else {
        let _ = respond(&mut tls, "400 Bad Request", "text/plain", b"Bad request").await;
        return;
    };

    if head.method != "GET" {
        let _ = respond(
            &mut tls,
            "405 Method Not Allowed",
            "text/plain",
            b"Method not allowed",
        )
        .await;
        return;
    }

    match (head.path.as_str(), head.upgrade) {
        ("/ws", true) => {
            // A web page on another site could open this socket from the user's
            // browser. Browsers always say which site they are on, so refuse any
            // that is not this one.
            if !head.origin_is_ours() {
                warn!(%peer, origin = ?head.origin, "Refusing a WebSocket from another site");
                let _ = respond(&mut tls, "403 Forbidden", "text/plain", b"Forbidden").await;
                return;
            }
            serve_socket(Replay::new(raw, tls), peer, connections).await;
        }
        ("/" | "/index.html", false) => {
            let _ = respond(
                &mut tls,
                "200 OK",
                "text/html; charset=utf-8",
                PAGE.as_bytes(),
            )
            .await;
        }
        ("/favicon.ico", _) => {
            let _ = respond(&mut tls, "204 No Content", "text/plain", b"").await;
        }
        _ => {
            let _ = respond(&mut tls, "404 Not Found", "text/plain", b"Not found").await;
        }
    }
}

async fn serve_socket<S>(stream: S, peer: SocketAddr, connections: mpsc::Sender<WebConnection>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let config = WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..Default::default()
    };
    let socket = match tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        tokio_tungstenite::accept_async_with_config(stream, Some(config)),
    )
    .await
    {
        Ok(Ok(socket)) => socket,
        Ok(Err(e)) => {
            debug!(%peer, "WebSocket upgrade failed: {e}");
            return;
        }
        Err(_) => return,
    };
    info!(%peer, "Browser connected");

    let (to_browser, mut from_session) = mpsc::channel::<String>(32);
    let (to_session, from_browser) = mpsc::channel::<String>(32);
    let connection = WebConnection {
        peer,
        outgoing: to_browser,
        incoming: from_browser,
    };
    if connections.send(connection).await.is_err() {
        return;
    }

    let (mut sink, mut stream) = socket.split();
    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.reset();

    loop {
        tokio::select! {
            outgoing = from_session.recv() => {
                // The session dropped its end: it is over, so close the socket.
                let Some(text) = outgoing else { break };
                let sent = tokio::time::timeout(HANDSHAKE_TIMEOUT, sink.send(Message::Text(text)));
                if !matches!(sent.await, Ok(Ok(()))) {
                    break;
                }
            }
            _ = keepalive.tick() => {
                if sink.send(Message::Ping(Vec::new())).await.is_err() {
                    break;
                }
            }
            incoming = tokio::time::timeout(IDLE_TIMEOUT, stream.next()) => match incoming {
                Ok(Some(Ok(Message::Text(text)))) => {
                    // A full queue means the session is not keeping up. Dropping is
                    // better than waiting here.
                    if to_session.try_send(text).is_err() && to_session.is_closed() {
                        break;
                    }
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => break,
                Ok(Some(Ok(_))) => {}
            },
        }
    }
    let _ = sink.close().await;
    info!(%peer, "Browser disconnected");
}

/// Reads up to the blank line which ends the request head.
async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        raw.extend_from_slice(&chunk[..n]);
        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(raw);
        }
        if raw.len() > MAX_HEAD_BYTES {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
}

async fn respond<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    // The page takes nothing from other sites and gives nothing to them. Inline
    // script is allowed because the page is one file with no outside links.
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; \
         style-src 'unsafe-inline'; connect-src 'self' wss:; media-src blob: 'self'; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

/// The parts of a request which we use.
#[derive(Debug, PartialEq, Eq)]
struct Head {
    method: String,
    path: String,
    host: Option<String>,
    origin: Option<String>,
    upgrade: bool,
}

impl Head {
    fn parse(raw: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(raw).ok()?;
        let mut lines = text.split("\r\n");

        let mut first = lines.next()?.split_whitespace();
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if !version.starts_with("HTTP/1.") {
            return None;
        }
        // Query strings are not used.
        let path = target.split('?').next()?.to_string();

        let (mut host, mut origin, mut upgrade) = (None, None, false);
        for line in lines.take_while(|l| !l.is_empty()) {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "host" => host = Some(value.to_string()),
                "origin" => origin = Some(value.to_string()),
                "upgrade" => upgrade = value.eq_ignore_ascii_case("websocket"),
                _ => {}
            }
        }
        Some(Self {
            method: method.to_string(),
            path,
            host,
            origin,
            upgrade,
        })
    }

    /// A browser sends `Origin` on every WebSocket. It must be this very server.
    /// Something which sends no `Origin` is not a browser, so it is no
    /// cross-site risk, and it still has to pass Allow and the code.
    fn origin_is_ours(&self) -> bool {
        match (&self.origin, &self.host) {
            (None, _) => true,
            (Some(origin), Some(host)) => origin.eq_ignore_ascii_case(&format!("https://{host}")),
            (Some(_), None) => false,
        }
    }
}

/// A stream which first gives back bytes already read, then continues with the
/// real one.
struct Replay<S> {
    prefix: Vec<u8>,
    position: usize,
    inner: S,
}

impl<S> Replay<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            position: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Replay<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.position < self.prefix.len() {
            let left = &self.prefix[self.position..];
            let n = left.len().min(buf.remaining());
            buf.put_slice(&left[..n]);
            self.position += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Replay<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPGRADE: &[u8] = b"GET /ws HTTP/1.1\r\nHost: 192.168.1.5:7380\r\nUpgrade: websocket\r\n\
        Connection: Upgrade\r\nOrigin: https://192.168.1.5:7380\r\n\
        Sec-WebSocket-Key: x3JJHMbDL1EzLkh9GBhXDw==\r\nSec-WebSocket-Version: 13\r\n\r\n";

    #[test]
    fn reads_a_websocket_request() {
        let head = Head::parse(UPGRADE).expect("parses");
        assert_eq!(head.method, "GET");
        assert_eq!(head.path, "/ws");
        assert!(head.upgrade);
        assert!(head.origin_is_ours());
    }

    #[test]
    fn header_names_are_not_case_sensitive_and_the_query_is_ignored() {
        let head = Head::parse(b"GET /?x=1 HTTP/1.1\r\nHOST: a:1\r\nuPGRADE: WebSocket\r\n\r\n")
            .expect("parses");
        assert_eq!(head.path, "/");
        assert_eq!(head.host.as_deref(), Some("a:1"));
        assert!(head.upgrade);
    }

    #[test]
    fn a_socket_opened_by_another_site_is_refused() {
        let mut head = Head::parse(UPGRADE).expect("parses");
        head.origin = Some("https://evil.example".to_string());
        assert!(!head.origin_is_ours());
        head.origin = Some("http://192.168.1.5:7380".to_string());
        assert!(!head.origin_is_ours(), "plain http is not our origin");
        head.host = None;
        assert!(!head.origin_is_ours());
        head.origin = None;
        assert!(head.origin_is_ours(), "no origin means not a browser");
    }

    #[test]
    fn rubbish_is_not_a_request() {
        assert_eq!(Head::parse(b"\x16\x03\x01 not http\r\n\r\n"), None);
        assert_eq!(Head::parse(b"GET / SPDY/3\r\n\r\n"), None);
        assert_eq!(Head::parse(b"GET /\r\n\r\n"), None);
        assert_eq!(
            Head::parse(b"GET / HTTP/1.1\r\nno colon here\r\n\r\n"),
            None
        );
    }

    #[tokio::test]
    async fn replay_gives_back_what_was_read_then_the_rest() {
        let (mut near, far) = tokio::io::duplex(64);
        near.write_all(b"world").await.expect("write");
        let mut replay = Replay::new(b"hello ".to_vec(), far);
        let mut out = [0u8; 11];
        replay.read_exact(&mut out).await.expect("read");
        assert_eq!(&out, b"hello world");

        replay.write_all(b"back").await.expect("write back");
        let mut back = [0u8; 4];
        near.read_exact(&mut back).await.expect("read back");
        assert_eq!(&back, b"back");
    }

    #[test]
    fn the_page_has_no_outside_links() {
        for needle in ["http://", "src=\"https://", "href=\"https://", "@import"] {
            assert!(!PAGE.contains(needle), "page refers to {needle}");
        }
    }
}
