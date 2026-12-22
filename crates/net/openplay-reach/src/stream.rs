//! One end of a pipe through the relay, as an ordinary byte stream.

use futures_util::{ready, Sink, Stream};
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Biggest piece written as one frame. A TLS record, which is what gets written
/// here, is a little over 16 KiB at most.
const MAX_WRITE: usize = 32 * 1024;

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A pipe to the other side, through a relay which can read and change what it
/// carries. Run TLS on top of it, never plain data.
///
/// For a receiver this goes to `SignalingServer::stream_feed`, and for a sender to
/// `SignalingClient::connect_over`.
pub struct RelayStream {
    ws: Socket,
    /// The part of the last frame which was not read yet.
    unread: Vec<u8>,
    at: usize,
}

impl RelayStream {
    pub(crate) fn new(ws: Socket) -> Self {
        Self {
            ws,
            unread: Vec::new(),
            at: 0,
        }
    }
}

impl std::fmt::Debug for RelayStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayStream").finish_non_exhaustive()
    }
}

impl AsyncRead for RelayStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // An empty frame must not be passed on: reading nothing means the end.
        while self.at == self.unread.len() {
            match ready!(Pin::new(&mut self.ws).poll_next(cx)) {
                Some(Ok(Message::Binary(bytes))) => {
                    self.unread = bytes;
                    self.at = 0;
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Poll::Ready(Ok(())),
                Some(Ok(_)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "The relay sent text inside the pipe",
                    )))
                }
                Some(Err(e)) => return Poll::Ready(Err(broken(e))),
            }
        }
        let n = buf.remaining().min(self.unread.len() - self.at);
        buf.put_slice(&self.unread[self.at..self.at + n]);
        self.at += n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for RelayStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Not ready means the last frame is still in the buffer, so at most one waits.
        ready!(Pin::new(&mut self.ws).poll_ready(cx)).map_err(broken)?;
        let piece = &buf[..buf.len().min(MAX_WRITE)];
        Pin::new(&mut self.ws)
            .start_send(Message::Binary(piece.to_vec()))
            .map_err(broken)?;
        Poll::Ready(Ok(piece.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.ws).poll_flush(cx).map_err(broken)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.ws).poll_close(cx).map_err(broken)
    }
}

fn broken(error: WsError) -> io::Error {
    match error {
        WsError::Io(e) => e,
        WsError::ConnectionClosed | WsError::AlreadyClosed => io::ErrorKind::BrokenPipe.into(),
        other => io::Error::other(other),
    }
}
