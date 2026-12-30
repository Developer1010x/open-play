//! The small part of HTTP/1.1 the receiver needs: one request head, a body
//! with a length or in chunks, one answer. Every length is bounded here; the
//! times are bounded by the caller (`server.rs`).

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Why a request could not be read. Never holds what the sender sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    #[error("the connection closed in the middle of a request")]
    Closed,
    #[error("the request head is malformed")]
    BadHead,
    #[error("the request head is too long")]
    HeadTooLong,
    #[error("the body's length is given twice, in two ways, or not as a number")]
    BadLength,
    #[error("the chunked body is malformed")]
    BadChunk,
    #[error("the body is larger than allowed")]
    BodyTooLarge,
}

/// The request line and the headers the receiver looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub method: String,
    pub path: String,
    pub body: Body,
    /// `Expect: 100-continue`: the sender waits for a go-ahead before the body.
    pub expects_continue: bool,
    /// The sender asked for the connection to be closed after the answer.
    pub close: bool,
}

/// Where the reading of a body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// This many bytes are still to come.
    Length(u64),
    /// A chunk-size line is next.
    ChunkSize,
    /// This many bytes of the current chunk are still to come.
    ChunkData(u64),
    /// The line end after a chunk's data is next.
    ChunkEnd,
    /// Trailer lines after the last chunk; this many more are allowed.
    Trailers(u8),
    Done,
}

const MAX_HEADERS: usize = 48;
const MAX_LINE: usize = 256;
const MAX_TRAILERS: u8 = 16;
/// Most body bytes handed out by one [`Conn::body_chunk`].
const PIECE: usize = 64 * 1024;

/// One connection: the stream and the bytes read from it but not yet used.
pub struct Conn<S> {
    stream: S,
    buf: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Conn<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    /// Reads more into the buffer; `Ok(false)` when the peer closed.
    async fn fill(&mut self) -> Result<bool, HttpError> {
        let mut piece = [0u8; 16 * 1024];
        match self.stream.read(&mut piece).await {
            Ok(0) => Ok(false),
            Ok(n) => {
                self.buf.extend_from_slice(&piece[..n]);
                Ok(true)
            }
            Err(_) => Err(HttpError::Closed),
        }
    }

    /// The next request head, or `None` when the peer closed between
    /// requests. A head longer than `max` bytes is refused.
    pub async fn read_head(&mut self, max: usize) -> Result<Option<Head>, HttpError> {
        loop {
            let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
            let mut req = httparse::Request::new(&mut headers);
            match req.parse(&self.buf) {
                Ok(httparse::Status::Complete(used)) => {
                    if used > max {
                        return Err(HttpError::HeadTooLong);
                    }
                    let head = head_of(&req)?;
                    self.buf.drain(..used);
                    return Ok(Some(head));
                }
                Ok(httparse::Status::Partial) => {}
                Err(_) => return Err(HttpError::BadHead),
            }
            if self.buf.len() >= max {
                return Err(HttpError::HeadTooLong);
            }
            if !self.fill().await? {
                return if self.buf.is_empty() {
                    Ok(None)
                } else {
                    Err(HttpError::Closed)
                };
            }
        }
    }

    /// One line without its CRLF, at most [`MAX_LINE`] bytes.
    async fn line(&mut self) -> Result<Vec<u8>, HttpError> {
        loop {
            if let Some(at) = self.buf.windows(2).position(|w| w == b"\r\n") {
                if at > MAX_LINE {
                    return Err(HttpError::BadChunk);
                }
                let line = self.buf[..at].to_vec();
                self.buf.drain(..at + 2);
                return Ok(line);
            }
            if self.buf.len() > MAX_LINE {
                return Err(HttpError::BadChunk);
            }
            if !self.fill().await? {
                return Err(HttpError::Closed);
            }
        }
    }

    /// The next piece of the body, or `None` at its end. `body` is the
    /// state from the [`Head`], moved forward by each call.
    pub async fn body_chunk(&mut self, body: &mut Body) -> Result<Option<Vec<u8>>, HttpError> {
        loop {
            match *body {
                Body::Done => return Ok(None),
                Body::Length(0) => *body = Body::Done,
                Body::ChunkData(0) => *body = Body::ChunkEnd,
                Body::Length(n) | Body::ChunkData(n) => {
                    if self.buf.is_empty() && !self.fill().await? {
                        return Err(HttpError::Closed);
                    }
                    let take = n.min(self.buf.len().min(PIECE) as u64) as usize;
                    let piece: Vec<u8> = self.buf.drain(..take).collect();
                    let left = n - take as u64;
                    *body = match *body {
                        Body::Length(_) => Body::Length(left),
                        _ => Body::ChunkData(left),
                    };
                    return Ok(Some(piece));
                }
                Body::ChunkSize => {
                    let line = self.line().await?;
                    // Hexadecimal digits, then an optional `;extension`.
                    let digits = line.split(|b| *b == b';').next().unwrap_or(&[]);
                    let digits = std::str::from_utf8(digits)
                        .map_err(|_| HttpError::BadChunk)?
                        .trim();
                    if digits.is_empty()
                        || digits.len() > 16
                        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Err(HttpError::BadChunk);
                    }
                    let size = u64::from_str_radix(digits, 16).map_err(|_| HttpError::BadChunk)?;
                    *body = if size == 0 {
                        Body::Trailers(MAX_TRAILERS)
                    } else {
                        Body::ChunkData(size)
                    };
                }
                Body::ChunkEnd => {
                    if !self.line().await?.is_empty() {
                        return Err(HttpError::BadChunk);
                    }
                    *body = Body::ChunkSize;
                }
                Body::Trailers(left) => {
                    if self.line().await?.is_empty() {
                        *body = Body::Done;
                    } else if left == 0 {
                        return Err(HttpError::BadChunk);
                    } else {
                        *body = Body::Trailers(left - 1);
                    }
                }
            }
        }
    }

    /// A whole body of at most `max` bytes, in memory. For the small
    /// property lists only.
    pub async fn small_body(&mut self, body: &mut Body, max: usize) -> Result<Vec<u8>, HttpError> {
        if matches!(*body, Body::Length(n) if n > max as u64) {
            return Err(HttpError::BodyTooLarge);
        }
        let mut all = Vec::new();
        while let Some(piece) = self.body_chunk(body).await? {
            if all.len() + piece.len() > max {
                return Err(HttpError::BodyTooLarge);
            }
            all.extend_from_slice(&piece);
        }
        Ok(all)
    }

    /// Returns when the peer has closed the connection or it failed. Bytes
    /// that arrive meanwhile (a next request sent early) are kept, up to
    /// `max`; a peer that sends more than that is treated as gone.
    pub async fn peer_left(&mut self, max: usize) {
        while self.buf.len() <= max {
            if !matches!(self.fill().await, Ok(true)) {
                return;
            }
        }
    }

    /// Tells a sender that asked with `Expect: 100-continue` to send the body.
    pub async fn go_ahead(&mut self) -> Result<(), HttpError> {
        self.stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .map_err(|_| HttpError::Closed)?;
        self.stream.flush().await.map_err(|_| HttpError::Closed)
    }

    /// Writes one answer. A body is always a binary property list.
    pub async fn answer(&mut self, status: u16, body: &[u8], close: bool) -> Result<(), HttpError> {
        let mut head = format!(
            "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\n",
            reason(status),
            body.len()
        );
        if !body.is_empty() {
            head.push_str("Content-Type: application/octet-stream\r\n");
        }
        head.push_str(if close {
            "Connection: close\r\n\r\n"
        } else {
            "Connection: keep-alive\r\n\r\n"
        });
        let mut out = head.into_bytes();
        out.extend_from_slice(body);
        self.stream
            .write_all(&out)
            .await
            .map_err(|_| HttpError::Closed)?;
        self.stream.flush().await.map_err(|_| HttpError::Closed)
    }

    /// Ends our side and reads what the peer still sends, up to `max` bytes,
    /// so that an answer sent before the end of a body still reaches a peer
    /// that is busy writing. The caller bounds the time.
    pub async fn close_politely(&mut self, max: usize) {
        let _ = self.stream.shutdown().await;
        self.buf.clear();
        let mut seen = 0;
        let mut piece = [0u8; 16 * 1024];
        while seen < max {
            match self.stream.read(&mut piece).await {
                Ok(0) | Err(_) => break,
                Ok(n) => seen += n,
            }
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn head_of(req: &httparse::Request<'_, '_>) -> Result<Head, HttpError> {
    let (Some(method), Some(path)) = (req.method, req.path) else {
        return Err(HttpError::BadHead);
    };
    let mut length: Option<u64> = None;
    let mut chunked = false;
    let mut expects_continue = false;
    // HTTP/1.0 closes unless told otherwise; this receiver always closes it.
    let mut close = req.version == Some(0);
    for h in req.headers.iter() {
        let value = std::str::from_utf8(h.value)
            .map_err(|_| HttpError::BadHead)?
            .trim();
        if h.name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HttpError::BadLength);
            }
            length = Some(value.parse().map_err(|_| HttpError::BadLength)?);
        } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") {
                return Err(HttpError::BadLength);
            }
            chunked = true;
        } else if h.name.eq_ignore_ascii_case("expect") {
            expects_continue = value.eq_ignore_ascii_case("100-continue");
        } else if h.name.eq_ignore_ascii_case("connection") {
            close |= value
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("close"));
        }
    }
    let body = match (length, chunked) {
        // Both at once is how a request is smuggled past a parser.
        (Some(_), true) => return Err(HttpError::BadLength),
        (Some(n), false) => Body::Length(n),
        (None, true) => Body::ChunkSize,
        (None, false) => Body::Done,
    };
    Ok(Head {
        method: method.to_string(),
        path: path.to_string(),
        body,
        expects_continue,
        close,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    async fn conn_with(bytes: &[u8]) -> Conn<tokio::io::DuplexStream> {
        let (mut a, b) = duplex(1 << 20);
        a.write_all(bytes).await.unwrap();
        drop(a);
        Conn::new(b)
    }

    async fn whole(bytes: &[u8], max: usize) -> Result<(Head, Vec<u8>), HttpError> {
        let mut c = conn_with(bytes).await;
        let head = c.read_head(8192).await?.ok_or(HttpError::Closed)?;
        let mut body = head.body;
        let data = c.small_body(&mut body, max).await?;
        Ok((head, data))
    }

    #[tokio::test]
    async fn a_body_with_a_length_and_a_second_request() {
        let mut c = conn_with(
            b"POST /Ask HTTP/1.1\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\nhelloPOST /Upload HTTP/1.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        let head = c.read_head(8192).await.unwrap().unwrap();
        assert_eq!((head.method.as_str(), head.path.as_str()), ("POST", "/Ask"));
        assert!(head.expects_continue && !head.close);
        let mut body = head.body;
        assert_eq!(c.small_body(&mut body, 5).await.unwrap(), b"hello");
        let next = c.read_head(8192).await.unwrap().unwrap();
        assert_eq!(next.path, "/Upload");
        assert!(next.close);
        assert_eq!(next.body, Body::Done);
        assert_eq!(c.read_head(8192).await, Ok(None));
    }

    #[tokio::test]
    async fn a_chunked_body_is_put_together() {
        let (_, data) = whole(
            b"POST /Upload HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\nA;x=y\r\n0123456789\r\n0\r\nTrailer: x\r\n\r\n",
            100,
        )
        .await
        .unwrap();
        assert_eq!(data, b"abc0123456789");
    }

    #[tokio::test]
    async fn bad_lengths_and_heads_are_refused() {
        for bad in [
            &b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx"[..],
            b"POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: +1\r\n\r\nx",
            b"POST / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
        ] {
            assert_eq!(whole(bad, 100).await, Err(HttpError::BadLength));
        }
        assert_eq!(
            whole(b"\x16\x03\x01 not http\r\n\r\n", 100).await,
            Err(HttpError::BadHead)
        );
        assert_eq!(
            whole(b"POST / HTTP/1.1\r\nHost", 100).await,
            Err(HttpError::Closed)
        );
        let mut long = b"POST / HTTP/1.1\r\nX: ".to_vec();
        long.extend(std::iter::repeat_n(b'a', 9000));
        assert_eq!(whole(&long, 100).await, Err(HttpError::HeadTooLong));
        let mut many = b"POST / HTTP/1.1\r\n".to_vec();
        for _ in 0..MAX_HEADERS + 1 {
            many.extend_from_slice(b"X: y\r\n");
        }
        many.extend_from_slice(b"\r\n");
        assert_eq!(whole(&many, 100).await, Err(HttpError::BadHead));
    }

    #[tokio::test]
    async fn bodies_over_the_limit_and_bad_chunks_are_refused() {
        assert_eq!(
            whole(b"POST / HTTP/1.1\r\nContent-Length: 101\r\n\r\n", 100).await,
            Err(HttpError::BodyTooLarge)
        );
        let chunked = b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        for (body, want) in [
            (
                &b"4\r\nabcd\r\n4\r\nabcd\r\n0\r\n\r\n"[..],
                HttpError::BodyTooLarge,
            ),
            (b"zz\r\nabcd\r\n", HttpError::BadChunk),
            (b"-4\r\nabcd\r\n", HttpError::BadChunk),
            (b"\r\nabcd\r\n", HttpError::BadChunk),
            (b"11111111111111111\r\n", HttpError::BadChunk),
            (b"4\r\nabcdXX\r\n", HttpError::BadChunk),
            (b"4\r\nab", HttpError::Closed),
            (b"4\r\nabcd\r\n0\r\n", HttpError::Closed),
        ] {
            let mut all = chunked.to_vec();
            all.extend_from_slice(body);
            assert_eq!(whole(&all, 6).await, Err(want), "{body:?}");
        }
        let mut all = chunked.to_vec();
        all.extend_from_slice(b"0\r\n");
        for _ in 0..MAX_TRAILERS as usize + 1 {
            all.extend_from_slice(b"T: v\r\n");
        }
        all.extend_from_slice(b"\r\n");
        assert_eq!(whole(&all, 6).await, Err(HttpError::BadChunk));
        let mut all = chunked.to_vec();
        all.extend(std::iter::repeat_n(b'1', 400));
        assert_eq!(whole(&all, 6).await, Err(HttpError::BadChunk));
    }
}
