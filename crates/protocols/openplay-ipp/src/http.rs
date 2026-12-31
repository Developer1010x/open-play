//! The little of HTTP/1.1 an IPP printer needs: a request head, a body with
//! Content-Length or chunked coding, `100 Continue`, and a response.
//!
//! The head goes through `httparse`; the rules a print client never needs are
//! refused before anything of IPP is read. A web page in a browser on the
//! same network can make that browser send requests to this port, so a
//! request that carries `Origin`, `Referer`, `Cookie` or a `Sec-Fetch-*`
//! header is refused, and so is a `Host` that is neither an IP address nor
//! our own `.local` name (a page under an outside name that was pointed at
//! this computer). Ambiguous framing, which is what request smuggling is made
//! of, is refused outright.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{timeout, timeout_at, Instant};

use crate::attr::{AttrError, Message, Scanner};

/// Longest request head, with its final empty line.
pub const MAX_HEAD: usize = 8 * 1024;
/// Longest body: the IPP attributes and the document together.
pub const MAX_BODY: u64 = 64 * 1024 * 1024;
/// Longest chunk-size line, without its CRLF. Sixteen hex digits is a `u64`.
pub const MAX_CHUNK_LINE: usize = 16;
/// The whole head must arrive within this.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// A read of the body or a write that makes no progress for this long ends
/// the connection.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// The IPP header and attributes of a request must arrive within this,
/// however slowly they drip in. They are a few hundred bytes.
pub const ATTRIBUTES_TIMEOUT: Duration = Duration::from_secs(30);

const MAX_HEADERS: usize = 32;
const READ_STEP: usize = 16 * 1024;

/// Why a request head was refused. Each has the HTTP status sent back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refusal {
    #[error("the request head is longer than {MAX_HEAD} bytes")]
    HeadTooLong,
    #[error("a line that does not end with CR LF")]
    BareLineEnd,
    #[error("a header continued on a second line")]
    Folded,
    #[error("not an HTTP request")]
    Malformed,
    #[error("the method is not POST")]
    Method,
    #[error("not HTTP/1.1")]
    Version,
    #[error("the path is not the printer's")]
    Path,
    #[error("Content-Type is not application/ipp")]
    ContentType,
    #[error("a header only a web browser sends")]
    BrowserHeader,
    #[error("Host is not an IP address or this printer's name")]
    Host,
    #[error("both Content-Length and Transfer-Encoding")]
    LengthAndEncoding,
    #[error("more than one Content-Length")]
    DuplicateLength,
    #[error("Content-Length is not a plain number")]
    BadLength,
    #[error("a transfer coding other than exactly chunked")]
    Encoding,
    #[error("no Content-Length and no Transfer-Encoding")]
    NoBody,
    #[error("the body is larger than {MAX_BODY} bytes")]
    TooLarge,
    #[error("an Expect other than 100-continue")]
    Expect,
}

impl Refusal {
    /// The HTTP status for this refusal.
    pub fn status(self) -> u16 {
        match self {
            Self::HeadTooLong => 431,
            Self::Method => 405,
            Self::Version => 505,
            Self::Path => 404,
            Self::ContentType => 415,
            Self::BrowserHeader => 403,
            Self::Encoding => 501,
            Self::NoBody => 411,
            Self::TooLarge => 413,
            Self::Expect => 417,
            Self::BareLineEnd
            | Self::Folded
            | Self::Malformed
            | Self::Host
            | Self::LengthAndEncoding
            | Self::DuplicateLength
            | Self::BadLength => 400,
        }
    }
}

/// Why reading or writing stopped.
#[derive(Debug, Error)]
pub enum HttpError {
    #[error("refused: {0}")]
    Refused(#[from] Refusal),
    #[error("the other end closed the connection between requests")]
    Closed,
    #[error("the other end closed the connection in the middle of a request")]
    Truncated,
    #[error("nothing arrived in time")]
    Timeout,
    #[error("a chunk that is not a plain hex size, CR LF, the bytes, CR LF")]
    BadChunk,
    #[error("the body is larger than {MAX_BODY} bytes")]
    BodyTooLarge,
    #[error("not an IPP message: {0}")]
    Attr(#[from] AttrError),
    #[error("connection error: {0}")]
    Io(#[from] std::io::Error),
}

/// How the body is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    Length(u64),
    Chunked,
}

/// A request head as sent, before any rule but the line rules is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHead {
    pub method: String,
    pub path: String,
    /// The `x` of `HTTP/1.x`.
    pub minor_version: u8,
    /// Names as sent, values without the spaces around them.
    pub headers: Vec<(String, Vec<u8>)>,
}

/// A request head that passed every rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub path: String,
    pub framing: Framing,
    /// The client waits for `100 Continue` before it sends the body.
    pub expect_continue: bool,
    /// The client asked for the connection to end after this request.
    pub close: bool,
}

fn trim(value: &[u8]) -> &[u8] {
    value.trim_ascii()
}

impl RawHead {
    /// Parses a head: `bytes` is everything up to and with the empty line.
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() > MAX_HEAD {
            return Err(Refusal::HeadTooLong);
        }
        // Every CR is followed by LF and every LF follows a CR: a server and
        // a proxy that disagree on a lone one disagree on where a head ends.
        for (i, &b) in bytes.iter().enumerate() {
            let lone_lf = b == b'\n' && (i == 0 || bytes[i - 1] != b'\r');
            let lone_cr = b == b'\r' && bytes.get(i + 1) != Some(&b'\n');
            if lone_lf || lone_cr {
                return Err(Refusal::BareLineEnd);
            }
        }
        if bytes.starts_with(b"\r\n") {
            return Err(Refusal::Malformed);
        }
        // A line that starts with a space or tab continues the header before.
        if bytes
            .windows(3)
            .any(|w| w[..2] == *b"\r\n" && matches!(w[2], b' ' | b'\t'))
        {
            return Err(Refusal::Folded);
        }
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(bytes) {
            Ok(httparse::Status::Complete(used)) if used == bytes.len() => {}
            _ => return Err(Refusal::Malformed),
        }
        let (Some(method), Some(path), Some(minor_version)) =
            (request.method, request.path, request.version)
        else {
            return Err(Refusal::Malformed);
        };
        Ok(Self {
            method: method.to_string(),
            path: path.to_string(),
            minor_version,
            headers: request
                .headers
                .iter()
                .map(|h| (h.name.to_string(), trim(h.value).to_vec()))
                .collect(),
        })
    }

    fn values<'a>(&'a self, name: &'static str) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_slice())
    }

    /// The one value of a header that must be there exactly once.
    fn only(&self, name: &'static str) -> Option<&[u8]> {
        let mut values = self.values(name);
        let first = values.next()?;
        values.next().is_none().then_some(first)
    }

    /// How the body is delimited, or why that cannot be told safely.
    pub fn framing(&self) -> Result<Framing, Refusal> {
        let lengths = self.values("content-length").count();
        let codings = self.values("transfer-encoding").count();
        match (lengths, codings) {
            (0, 0) => Err(Refusal::NoBody),
            (0, 1) => {
                let coding = self.only("transfer-encoding").unwrap_or_default();
                if coding.eq_ignore_ascii_case(b"chunked") {
                    Ok(Framing::Chunked)
                } else {
                    Err(Refusal::Encoding)
                }
            }
            (0, _) => Err(Refusal::Encoding),
            (1, 0) => {
                let digits = self.only("content-length").unwrap_or_default();
                // Digits only: no sign, no space, no comma-joined list.
                if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                    return Err(Refusal::BadLength);
                }
                let length = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| d.parse::<u64>().ok())
                    .ok_or(Refusal::TooLarge)?;
                if length > MAX_BODY {
                    return Err(Refusal::TooLarge);
                }
                Ok(Framing::Length(length))
            }
            (_, 0) => Err(Refusal::DuplicateLength),
            _ => Err(Refusal::LengthAndEncoding),
        }
    }

    /// Applies every rule. `local_name` is this printer's mDNS host name
    /// (`something.local`) and `path` the one path it serves.
    pub fn check(&self, local_name: &str, path: &str) -> Result<Head, Refusal> {
        if self.method != "POST" {
            return Err(Refusal::Method);
        }
        if self.minor_version != 1 {
            return Err(Refusal::Version);
        }
        if self.headers.iter().any(|(name, _)| {
            let name = name.to_ascii_lowercase();
            matches!(name.as_str(), "origin" | "referer" | "cookie")
                || name.starts_with("sec-fetch-")
        }) {
            return Err(Refusal::BrowserHeader);
        }
        match self.only("host") {
            Some(host) if host_allowed(host, local_name) => {}
            _ => return Err(Refusal::Host),
        }
        match self.only("content-type") {
            Some(ty) if ty.eq_ignore_ascii_case(b"application/ipp") => {}
            _ => return Err(Refusal::ContentType),
        }
        let framing = self.framing()?;
        let mut expects = self.values("expect");
        let expect_continue = match (expects.next(), expects.next()) {
            (None, _) => false,
            (Some(e), None) if e.eq_ignore_ascii_case(b"100-continue") => true,
            _ => return Err(Refusal::Expect),
        };
        if self.path != path {
            return Err(Refusal::Path);
        }
        let close = self.values("connection").any(|v| {
            v.split(|&b| b == b',')
                .any(|token| trim(token).eq_ignore_ascii_case(b"close"))
        });
        Ok(Head {
            path: self.path.clone(),
            framing,
            expect_continue,
            close,
        })
    }
}

/// True for `1.2.3.4`, `[::1]` and `local_name` (any case, with or without a
/// final dot), each with or without `:port`. Nothing else: no other name, no
/// user part, no IPv6 address without brackets.
fn host_allowed(host: &[u8], local_name: &str) -> bool {
    let Ok(host) = std::str::from_utf8(host) else {
        return false;
    };
    let port_ok = |port: &str| {
        !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())
    };
    if let Some(rest) = host.strip_prefix('[') {
        let Some((address, after)) = rest.split_once(']') else {
            return false;
        };
        let port = after.strip_prefix(':');
        return address.parse::<Ipv6Addr>().is_ok()
            && (after.is_empty() || port.is_some_and(port_ok));
    }
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port_ok(port) => name,
        Some(_) => return false,
        None => host,
    };
    if name.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let plain = |n: &str| n.strip_suffix('.').unwrap_or(n).to_ascii_lowercase();
    let ours = plain(local_name);
    ours.ends_with(".local") && plain(name) == ours
}

/// Where the reading of one body stands.
#[derive(Debug)]
pub struct Body {
    state: BodyState,
    /// Bytes of chunks announced so far.
    total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyState {
    Length(u64),
    ChunkSize,
    ChunkData(u64),
    ChunkEnd,
    LastLine,
    Done,
}

impl Body {
    pub fn new(framing: Framing) -> Self {
        let state = match framing {
            Framing::Length(0) => BodyState::Done,
            Framing::Length(n) => BodyState::Length(n),
            Framing::Chunked => BodyState::ChunkSize,
        };
        Self { state, total: 0 }
    }

    /// True once the last byte of the body, and of its framing, was read.
    pub fn is_done(&self) -> bool {
        self.state == BodyState::Done
    }
}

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

    /// Reads once from the stream into `buf`. `Ok(false)`: the stream ended.
    async fn fill(&mut self, deadline: Option<Instant>) -> Result<bool, HttpError> {
        let mut step = [0u8; READ_STEP];
        let read = self.stream.read(&mut step);
        let n = match deadline {
            Some(at) => timeout_at(at, read).await,
            None => timeout(IDLE_TIMEOUT, read).await,
        }
        .map_err(|_| HttpError::Timeout)??;
        self.buf.extend_from_slice(&step[..n]);
        Ok(n > 0)
    }

    /// Reads one request head and returns its bytes, for [`RawHead::parse`].
    /// The whole head has [`HEAD_TIMEOUT`], however slowly it drips in.
    pub async fn read_head(&mut self) -> Result<Vec<u8>, HttpError> {
        let deadline = Instant::now() + HEAD_TIMEOUT;
        let mut searched = 0usize;
        loop {
            // Look again only at the new bytes (and the 3 before them).
            let from = searched.saturating_sub(3);
            if let Some(at) = self.buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
                let end = from + at + 4;
                if end > MAX_HEAD {
                    return Err(Refusal::HeadTooLong.into());
                }
                let rest = self.buf.split_off(end);
                return Ok(std::mem::replace(&mut self.buf, rest));
            }
            searched = self.buf.len();
            if self.buf.len() >= MAX_HEAD {
                return Err(Refusal::HeadTooLong.into());
            }
            if !self.fill(Some(deadline)).await? {
                return Err(if self.buf.is_empty() {
                    HttpError::Closed
                } else {
                    HttpError::Truncated
                });
            }
        }
    }

    /// Makes sure `n` bytes are in `buf`.
    async fn need(&mut self, n: usize) -> Result<(), HttpError> {
        while self.buf.len() < n {
            if !self.fill(None).await? {
                return Err(HttpError::Truncated);
            }
        }
        Ok(())
    }

    /// Reads exactly CR LF.
    async fn line_end(&mut self) -> Result<(), HttpError> {
        self.need(2).await?;
        if !self.buf.starts_with(b"\r\n") {
            return Err(HttpError::BadChunk);
        }
        self.buf.drain(..2);
        Ok(())
    }

    /// Reads up to `out.len()` bytes of the body. `Ok(0)`: the body is over
    /// (or `out` is empty).
    pub async fn read_body(&mut self, body: &mut Body, out: &mut [u8]) -> Result<usize, HttpError> {
        loop {
            match body.state {
                BodyState::Done => return Ok(0),
                BodyState::Length(left) | BodyState::ChunkData(left) => {
                    if out.is_empty() {
                        return Ok(0);
                    }
                    self.need(1).await?;
                    let n = usize::try_from(left)
                        .unwrap_or(usize::MAX)
                        .min(out.len())
                        .min(self.buf.len());
                    out[..n].copy_from_slice(&self.buf[..n]);
                    self.buf.drain(..n);
                    let left = left - n as u64;
                    body.state = match (body.state, left) {
                        (BodyState::Length(_), 0) => BodyState::Done,
                        (BodyState::Length(_), _) => BodyState::Length(left),
                        (_, 0) => BodyState::ChunkEnd,
                        _ => BodyState::ChunkData(left),
                    };
                    return Ok(n);
                }
                BodyState::ChunkSize => {
                    // 1 to 16 hex digits, then CR LF; no extension, no space.
                    let line = loop {
                        let seen = &self.buf[..self.buf.len().min(MAX_CHUNK_LINE + 2)];
                        if let Some(at) = seen.windows(2).position(|w| w == b"\r\n") {
                            break at;
                        }
                        if seen.len() == MAX_CHUNK_LINE + 2 {
                            return Err(HttpError::BadChunk);
                        }
                        self.need(self.buf.len() + 1).await?;
                    };
                    let digits = &self.buf[..line];
                    if digits.is_empty() || !digits.iter().all(u8::is_ascii_hexdigit) {
                        return Err(HttpError::BadChunk);
                    }
                    let size = std::str::from_utf8(digits)
                        .ok()
                        .and_then(|d| u64::from_str_radix(d, 16).ok())
                        .ok_or(HttpError::BadChunk)?;
                    self.buf.drain(..line + 2);
                    body.total = body.total.saturating_add(size);
                    if body.total > MAX_BODY {
                        return Err(HttpError::BodyTooLarge);
                    }
                    body.state = if size == 0 {
                        BodyState::LastLine
                    } else {
                        BodyState::ChunkData(size)
                    };
                }
                BodyState::ChunkEnd => {
                    self.line_end().await?;
                    body.state = BodyState::ChunkSize;
                }
                BodyState::LastLine => {
                    // Trailer fields are not accepted: the body ends here.
                    self.line_end().await?;
                    body.state = BodyState::Done;
                }
            }
        }
    }

    /// Reads the IPP header and attributes a body starts with. Returns the
    /// message and the bytes already read past it: the start of the document.
    pub async fn read_ipp(&mut self, body: &mut Body) -> Result<(Message, Vec<u8>), HttpError> {
        let reading = async {
            let mut bytes = Vec::new();
            let mut scanner = Scanner::new();
            let mut step = [0u8; 4096];
            loop {
                // The scanner refuses a section over its limit, so `bytes`
                // stays within that limit plus one step.
                if let Some(end) = scanner.advance(&bytes)? {
                    let rest = bytes.split_off(end);
                    return Ok((Message::decode(&bytes)?, rest));
                }
                let n = self.read_body(body, &mut step).await?;
                if n == 0 {
                    return Err(HttpError::Truncated);
                }
                bytes.extend_from_slice(&step[..n]);
            }
        };
        // One limit for the whole section: the idle limit alone lets a
        // sender hold a connection for days with a byte now and then.
        timeout(ATTRIBUTES_TIMEOUT, reading)
            .await
            .map_err(|_| HttpError::Timeout)?
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), HttpError> {
        timeout(IDLE_TIMEOUT, async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| HttpError::Timeout)?
        .map_err(HttpError::Io)
    }

    /// Tells a client that sent `Expect: 100-continue` to send the body.
    /// Call it only for a head that passed [`RawHead::check`].
    pub async fn send_continue(&mut self) -> Result<(), HttpError> {
        self.write(b"HTTP/1.1 100 Continue\r\n\r\n").await
    }

    /// Sends a response. `ipp` is the body of a `200`; any other status has
    /// none. With `close` the client is told the connection ends here.
    pub async fn respond(
        &mut self,
        status: u16,
        ipp: Option<&[u8]>,
        close: bool,
    ) -> Result<(), HttpError> {
        let body = ipp.unwrap_or_default();
        let mut out = format!(
            "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\n",
            reason(status),
            body.len()
        );
        if ipp.is_some() {
            out.push_str("Content-Type: application/ipp\r\n");
        }
        if close {
            out.push_str("Connection: close\r\n");
        }
        out.push_str("\r\n");
        let mut out = out.into_bytes();
        out.extend_from_slice(body);
        self.write(&out).await
    }

    /// Ends the connection without losing the last response: closes our
    /// side, then reads and drops a little of what the client still sends.
    /// A connection closed with unread bytes is reset, and a reset can
    /// overtake the response on its way. Bounded: 256 KiB and one second.
    pub async fn close(mut self) {
        let _ = timeout(Duration::from_secs(1), async {
            self.stream.shutdown().await?;
            let mut step = [0u8; 4096];
            let mut left = 256 * 1024;
            loop {
                let n = self.stream.read(&mut step).await?;
                if n == 0 || n >= left {
                    return Ok::<(), std::io::Error>(());
                }
                left -= n;
            }
        })
        .await;
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        417 => "Expectation Failed",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    const NAME: &str = "openplay-print-0a1b2c.local";
    const PATH: &str = "/ipp/print";

    fn head(lines: &[&str]) -> Vec<u8> {
        let mut text = lines.join("\r\n");
        text.push_str("\r\n\r\n");
        text.into_bytes()
    }

    fn good() -> Vec<&'static str> {
        vec![
            "POST /ipp/print HTTP/1.1",
            "Host: 192.168.1.20:8631",
            "Content-Type: application/ipp",
            "Content-Length: 12",
        ]
    }

    fn check(lines: &[&str]) -> Result<Head, Refusal> {
        RawHead::parse(&head(lines))?.check(NAME, PATH)
    }

    /// `good()` with the line that starts with `prefix` replaced by `with`
    /// (or removed, if `with` is empty).
    fn swap(prefix: &str, with: &[&'static str]) -> Vec<&'static str> {
        let mut lines: Vec<&str> = good()
            .into_iter()
            .filter(|l| !l.starts_with(prefix))
            .collect();
        lines.extend_from_slice(with);
        lines
    }

    #[test]
    fn a_plain_print_request_passes() {
        let ok = check(&good()).unwrap();
        assert_eq!(ok.framing, Framing::Length(12));
        assert!(!ok.expect_continue && !ok.close);
        let chunked = check(&swap(
            "Content-Length",
            &[
                "transfer-encoding: Chunked",
                "Expect: 100-continue",
                "Connection: keep-alive, close",
            ],
        ))
        .unwrap();
        assert_eq!(chunked.framing, Framing::Chunked);
        assert!(chunked.expect_continue && chunked.close);
    }

    #[test]
    fn length_and_encoding_together_are_refused() {
        let mut lines = good();
        lines.push("Transfer-Encoding: chunked");
        assert_eq!(check(&lines), Err(Refusal::LengthAndEncoding));
    }

    #[test]
    fn a_second_content_length_is_refused_even_if_equal() {
        let mut lines = good();
        lines.push("Content-Length: 12");
        assert_eq!(check(&lines), Err(Refusal::DuplicateLength));
    }

    #[test]
    fn a_content_length_that_is_not_plain_digits_is_refused() {
        for bad in ["+12", "-1", "12, 12", "0x10", "1 2", "", "12abc"] {
            let line: &'static str = format!("Content-Length: {bad}").leak();
            assert_eq!(
                check(&swap("Content-Length", &[line])),
                Err(Refusal::BadLength),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_body_over_the_limit_is_refused_from_its_length() {
        let over: &'static str = format!("Content-Length: {}", MAX_BODY + 1).leak();
        assert_eq!(
            check(&swap("Content-Length", &[over])),
            Err(Refusal::TooLarge)
        );
        let huge = "Content-Length: 99999999999999999999999999";
        assert_eq!(
            check(&swap("Content-Length", &[huge])),
            Err(Refusal::TooLarge)
        );
        let at: &'static str = format!("Content-Length: {MAX_BODY}").leak();
        assert!(check(&swap("Content-Length", &[at])).is_ok());
    }

    #[test]
    fn any_coding_but_exactly_chunked_is_refused() {
        for bad in [
            "gzip",
            "gzip, chunked",
            "chunked, chunked",
            "chunked;q=1",
            "identity",
            "xchunked",
            "",
        ] {
            let line: &'static str = format!("Transfer-Encoding: {bad}").leak();
            assert_eq!(
                check(&swap("Content-Length", &[line])),
                Err(Refusal::Encoding),
                "{bad}"
            );
        }
        let twice = swap(
            "Content-Length",
            &["Transfer-Encoding: chunked", "Transfer-Encoding: chunked"],
        );
        assert_eq!(check(&twice), Err(Refusal::Encoding));
    }

    #[test]
    fn no_length_and_no_coding_is_refused() {
        assert_eq!(check(&swap("Content-Length", &[])), Err(Refusal::NoBody));
    }

    #[test]
    fn a_folded_header_is_refused() {
        let mut lines = good();
        lines.push("X-Note: one");
        lines.push(" two");
        assert_eq!(check(&lines), Err(Refusal::Folded));
        lines.pop();
        lines.push("\ttwo");
        assert_eq!(check(&lines), Err(Refusal::Folded));
    }

    #[test]
    fn a_bare_lf_or_cr_is_refused() {
        let text = "POST /ipp/print HTTP/1.1\nHost: 10.0.0.1\r\nContent-Type: application/ipp\r\nContent-Length: 1\r\n\r\n";
        assert_eq!(RawHead::parse(text.as_bytes()), Err(Refusal::BareLineEnd));
        let text =
            "POST /ipp/print HTTP/1.1\r\nHost: 10.0.0.1\r\nX: a\rb\r\nContent-Length: 1\r\n\r\n";
        assert_eq!(RawHead::parse(text.as_bytes()), Err(Refusal::BareLineEnd));
        let text = "POST /ipp/print HTTP/1.1\r\nHost: 10.0.0.1\r\nX: a\nContent-Length: 1\r\n\r\n";
        assert_eq!(RawHead::parse(text.as_bytes()), Err(Refusal::BareLineEnd));
    }

    #[test]
    fn what_is_not_a_request_head_is_refused() {
        for bad in [
            &b"\r\nPOST /ipp/print HTTP/1.1\r\nHost: 10.0.0.1\r\n\r\n"[..],
            b"POST /ipp/print\r\n\r\n",
            b"POST /ipp/print HTTP/1.1\r\nHost : 10.0.0.1\r\n\r\n",
            b"POST /ipp/print HTTP/1.1\r\nHo\0st: 10.0.0.1\r\n\r\n",
            b"\x16\x03\x01\x02\x00\r\n\r\n",
            b"POST /ipp/print HTTP/1.1\r\nHost: 10.0.0.1\r\n\r\nPOST",
        ] {
            assert_eq!(RawHead::parse(bad), Err(Refusal::Malformed), "{bad:?}");
        }
        let mut many = good();
        many.extend(std::iter::repeat_n("X-A: b", MAX_HEADERS));
        assert_eq!(check(&many), Err(Refusal::Malformed));
        let long = vec![b'a'; MAX_HEAD + 1];
        assert_eq!(RawHead::parse(&long), Err(Refusal::HeadTooLong));
    }

    #[test]
    fn any_method_but_post_is_refused() {
        for method in ["GET", "PUT", "OPTIONS", "HEAD", "DELETE", "post", "CONNECT"] {
            let mut lines = good();
            let line: &'static str = format!("{method} /ipp/print HTTP/1.1").leak();
            lines[0] = line;
            assert_eq!(check(&lines), Err(Refusal::Method), "{method}");
        }
    }

    #[test]
    fn http_1_0_is_refused() {
        let mut lines = good();
        lines[0] = "POST /ipp/print HTTP/1.0";
        assert_eq!(check(&lines), Err(Refusal::Version));
    }

    #[test]
    fn another_path_is_refused() {
        for path in [
            "/",
            "/ipp/print/",
            "/ipp/print?x=1",
            "/admin",
            "http://evil.example/ipp/print",
        ] {
            let mut lines = good();
            let line: &'static str = format!("POST {path} HTTP/1.1").leak();
            lines[0] = line;
            assert_eq!(check(&lines), Err(Refusal::Path), "{path}");
        }
    }

    #[test]
    fn any_content_type_but_exactly_application_ipp_is_refused() {
        for bad in [
            "text/plain",
            "application/x-www-form-urlencoded",
            "multipart/form-data; boundary=x",
            "application/ipp; charset=utf-8",
            "application/ippx",
            "application/ipp, text/plain",
            "",
        ] {
            let line: &'static str = format!("Content-Type: {bad}").leak();
            assert_eq!(
                check(&swap("Content-Type", &[line])),
                Err(Refusal::ContentType),
                "{bad}"
            );
        }
        assert_eq!(check(&swap("Content-Type", &[])), Err(Refusal::ContentType));
        let twice = swap(
            "Content-Type",
            &[
                "Content-Type: application/ipp",
                "Content-Type: application/ipp",
            ],
        );
        assert_eq!(check(&twice), Err(Refusal::ContentType));
    }

    #[test]
    fn a_request_with_a_browser_header_is_refused() {
        for header in [
            "Origin: http://evil.example",
            "origin: null",
            "Referer: http://evil.example/page",
            "Cookie: a=b",
            "Sec-Fetch-Mode: no-cors",
            "Sec-Fetch-Site: cross-site",
            "SEC-FETCH-DEST: empty",
            "Sec-Fetch-Whatever-Comes-Next: 1",
        ] {
            let mut lines = good();
            lines.push(header);
            assert_eq!(check(&lines), Err(Refusal::BrowserHeader), "{header}");
        }
    }

    #[test]
    fn host_must_be_an_address_or_our_name() {
        for ok in [
            "192.168.1.20",
            "192.168.1.20:631",
            "[fe80::1]",
            "[fe80::1]:8631",
            "openplay-print-0a1b2c.local",
            "OpenPlay-Print-0A1B2C.local.:8631",
        ] {
            let line: &'static str = format!("Host: {ok}").leak();
            assert!(check(&swap("Host", &[line])).is_ok(), "{ok}");
        }
        for bad in [
            "evil.example",
            "evil.example:631",
            "rebind.evil.example.",
            "other-printer.local",
            "openplay-print-0a1b2c.local.evil.example",
            "localhost",
            "fe80::1",
            "[fe80::1",
            "[fe80::1]x",
            "[fe80::1]:",
            "192.168.1.20:",
            "192.168.1.20:port",
            "192.168.1.20:123456",
            "user@192.168.1.20",
            "192.168.1.20 evil.example",
            "",
        ] {
            let line: &'static str = format!("Host: {bad}").leak();
            assert_eq!(check(&swap("Host", &[line])), Err(Refusal::Host), "{bad}");
        }
        assert_eq!(check(&swap("Host", &[])), Err(Refusal::Host));
        let twice = swap("Host", &["Host: 10.0.0.1", "Host: 10.0.0.1"]);
        assert_eq!(check(&twice), Err(Refusal::Host));
        // A name is only ours if it is a .local name.
        let raw = RawHead::parse(&head(&swap("Host", &["Host: printer.example"]))).unwrap();
        assert_eq!(raw.check("printer.example", PATH), Err(Refusal::Host));
    }

    #[test]
    fn another_expectation_is_refused() {
        let mut lines = good();
        lines.push("Expect: 200-ok");
        assert_eq!(check(&lines), Err(Refusal::Expect));
        lines.pop();
        lines.extend(["Expect: 100-continue", "Expect: 100-continue"]);
        assert_eq!(check(&lines), Err(Refusal::Expect));
    }

    /// Writes `sent` to a connection, closes the writing side, and reads a
    /// head and then the whole body.
    async fn read_all(sent: &[u8]) -> Result<(Head, Vec<u8>), HttpError> {
        let (mut client, server) = duplex(256 * 1024);
        client.write_all(sent).await.unwrap();
        client.shutdown().await.unwrap();
        let mut conn = Conn::new(server);
        let head = RawHead::parse(&conn.read_head().await?)?.check(NAME, PATH)?;
        let mut body = Body::new(head.framing);
        let mut all = Vec::new();
        let mut step = [0u8; 7];
        loop {
            let n = conn.read_body(&mut body, &mut step).await?;
            if n == 0 {
                assert!(body.is_done());
                return Ok((head, all));
            }
            all.extend_from_slice(&step[..n]);
        }
    }

    fn chunked(body: &str) -> Vec<u8> {
        let mut sent = head(&swap("Content-Length", &["Transfer-Encoding: chunked"]));
        sent.extend_from_slice(body.as_bytes());
        sent
    }

    #[tokio::test]
    async fn a_body_with_a_length_is_read_and_no_further() {
        let mut sent = head(&good());
        sent.extend_from_slice(b"hello world!POST /next");
        let (_, body) = read_all(&sent).await.unwrap();
        assert_eq!(body, b"hello world!");
    }

    #[tokio::test]
    async fn a_chunked_body_is_put_together() {
        let (_, body) = read_all(&chunked(
            "5\r\nhello\r\n1\r\n \r\nA\r\nworld!!!!!\r\n0\r\n\r\n",
        ))
        .await
        .unwrap();
        assert_eq!(body, b"hello world!!!!!");
        let (_, empty) = read_all(&chunked("0\r\n\r\n")).await.unwrap();
        assert!(empty.is_empty());
    }

    #[tokio::test]
    async fn a_body_cut_short_is_an_error() {
        let mut sent = head(&good());
        sent.extend_from_slice(b"hello");
        assert!(matches!(read_all(&sent).await, Err(HttpError::Truncated)));
        for cut in [
            "5\r\nhel",
            "5\r\nhello",
            "5\r\nhello\r\n",
            "5\r\nhello\r\n0\r\n",
            "5",
        ] {
            assert!(
                matches!(read_all(&chunked(cut)).await, Err(HttpError::Truncated)),
                "{cut:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_chunk_size_line_that_is_not_plain_hex_is_refused() {
        for bad in [
            "5;name=value\r\nhello\r\n0\r\n\r\n",
            "5 \r\nhello\r\n0\r\n\r\n",
            " 5\r\nhello\r\n0\r\n\r\n",
            "+5\r\nhello\r\n0\r\n\r\n",
            "0x5\r\nhello\r\n0\r\n\r\n",
            "\r\nhello\r\n0\r\n\r\n",
            "5\nhello\r\n0\r\n\r\n",
            "00000000000000005\r\nhello\r\n0\r\n\r\n",
            "5\r\nhello!\r\n0\r\n\r\n",
            "5\r\nhello\n0\r\n\r\n",
            "5\r\nhello\r\n0\r\nX-Trailer: 1\r\n\r\n",
            "zz\r\n",
        ] {
            assert!(
                matches!(read_all(&chunked(bad)).await, Err(HttpError::BadChunk)),
                "{bad:?}"
            );
        }
        // Sixteen digits is the longest line taken.
        let (_, body) = read_all(&chunked("0000000000000005\r\nhello\r\n0\r\n\r\n"))
            .await
            .unwrap();
        assert_eq!(body, b"hello");
    }

    #[tokio::test]
    async fn chunks_that_add_up_past_the_limit_are_refused_from_their_sizes() {
        let over = format!("{:x}\r\n", MAX_BODY + 1);
        assert!(matches!(
            read_all(&chunked(&over)).await,
            Err(HttpError::BodyTooLarge)
        ));
        let wraps = "ffffffffffffffff\r\n";
        assert!(matches!(
            read_all(&chunked(wraps)).await,
            Err(HttpError::BodyTooLarge)
        ));
        // Two chunks, each under the limit, together over it.
        let half = usize::try_from(MAX_BODY / 2).unwrap() + 1;
        let mut sent = chunked(&format!("{half:x}\r\n"));
        sent.extend(std::iter::repeat_n(b'x', half));
        sent.extend_from_slice(format!("\r\n{half:x}\r\n").as_bytes());
        let (mut client, server) = duplex(64 * 1024);
        let writer = tokio::spawn(async move {
            let _ = client.write_all(&sent).await;
        });
        let mut conn = Conn::new(server);
        let head = RawHead::parse(&conn.read_head().await.unwrap()).unwrap();
        let mut body = Body::new(head.framing().unwrap());
        let mut step = vec![0u8; 64 * 1024];
        let end = loop {
            match conn.read_body(&mut body, &mut step).await {
                Ok(0) => panic!("the body ended"),
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        assert!(matches!(end, HttpError::BodyTooLarge));
        writer.abort();
    }

    #[tokio::test]
    async fn a_head_over_the_limit_is_refused_without_its_end() {
        let (mut client, server) = duplex(64 * 1024);
        let mut sent = b"POST /ipp/print HTTP/1.1\r\nX-Pad: ".to_vec();
        sent.resize(MAX_HEAD + 100, b'a');
        client.write_all(&sent).await.unwrap();
        let mut conn = Conn::new(server);
        assert!(matches!(
            conn.read_head().await,
            Err(HttpError::Refused(Refusal::HeadTooLong))
        ));
    }

    #[tokio::test]
    async fn a_closed_connection_is_told_apart_from_a_cut_head() {
        let (mut client, server) = duplex(1024);
        client.shutdown().await.unwrap();
        assert!(matches!(
            Conn::new(server).read_head().await,
            Err(HttpError::Closed)
        ));
        let (mut client, server) = duplex(1024);
        client.write_all(b"POST /ipp").await.unwrap();
        client.shutdown().await.unwrap();
        assert!(matches!(
            Conn::new(server).read_head().await,
            Err(HttpError::Truncated)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_head_that_drips_in_runs_out_of_time() {
        let (mut client, server) = duplex(1024);
        let started = Instant::now();
        let drip = tokio::spawn(async move {
            // One byte every 2 s: never idle for long, never finished.
            loop {
                client.write_all(b"X").await.unwrap();
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        assert!(matches!(
            Conn::new(server).read_head().await,
            Err(HttpError::Timeout)
        ));
        assert_eq!(started.elapsed(), HEAD_TIMEOUT);
        drip.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_body_runs_out_of_time() {
        let (mut client, server) = duplex(1024);
        let mut sent = head(&good());
        sent.extend_from_slice(b"hello");
        client.write_all(&sent).await.unwrap();
        let mut conn = Conn::new(server);
        let head = RawHead::parse(&conn.read_head().await.unwrap()).unwrap();
        let mut body = Body::new(head.framing().unwrap());
        let mut out = [0u8; 64];
        assert_eq!(conn.read_body(&mut body, &mut out).await.unwrap(), 5);
        let started = Instant::now();
        assert!(matches!(
            conn.read_body(&mut body, &mut out).await,
            Err(HttpError::Timeout)
        ));
        assert_eq!(started.elapsed(), IDLE_TIMEOUT);
        drop(client);
    }

    #[tokio::test]
    async fn the_ipp_message_is_split_from_the_document() {
        use crate::attr::{op, tag, Attr, Value};
        let mut message = Message::new([2, 0], op::PRINT_JOB, 9);
        message.push(Attr::new("job-name", Value::name("a")));
        let mut body_bytes = message.encode();
        body_bytes.extend_from_slice(b"%PDF-1.7 and more");
        let framed = |body: &[u8]| {
            let length: &'static str = format!("Content-Length: {}", body.len()).leak();
            let mut sent = head(&swap("Content-Length", &[length]));
            sent.extend_from_slice(body);
            sent
        };
        let read = |sent: Vec<u8>| async move {
            let (mut client, server) = duplex(256 * 1024);
            client.write_all(&sent).await.unwrap();
            client.shutdown().await.unwrap();
            let mut conn = Conn::new(server);
            let head = RawHead::parse(&conn.read_head().await.unwrap()).unwrap();
            let mut body = Body::new(head.framing().unwrap());
            let (message, mut rest) = conn.read_ipp(&mut body).await?;
            let mut step = [0u8; 64];
            loop {
                let n = conn.read_body(&mut body, &mut step).await?;
                if n == 0 {
                    return Ok::<_, HttpError>((message, rest));
                }
                rest.extend_from_slice(&step[..n]);
            }
        };
        let (got, document) = read(framed(&body_bytes)).await.unwrap();
        assert_eq!(got, message);
        assert_eq!(document, b"%PDF-1.7 and more");

        // Cut inside the attributes.
        assert!(matches!(
            read(framed(&body_bytes[..20])).await,
            Err(HttpError::Truncated)
        ));
        // No end tag within the limit: refused, not read for ever.
        let mut endless = vec![2, 0, 0, 2, 0, 0, 0, 1, tag::OPERATION];
        for _ in 0..200 {
            endless.extend_from_slice(&[tag::TEXT, 0, 1, b'a', 0x03, 0xe8]);
            endless.extend_from_slice(&[b'x'; 1000]);
        }
        assert!(matches!(
            read(framed(&endless)).await,
            Err(HttpError::Attr(AttrError::TooLong))
        ));
        // Not IPP at all.
        assert!(matches!(
            read(framed(b"name=value&other=1")).await,
            Err(HttpError::Attr(_) | HttpError::Truncated)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn attributes_that_drip_in_run_out_of_time() {
        use crate::attr::{op, Attr, Value};
        let mut message = Message::new([2, 0], op::PRINT_JOB, 9);
        message.push(Attr::new("job-name", Value::name("a")));
        let body_bytes = message.encode();
        let length: &'static str = format!("Content-Length: {}", body_bytes.len()).leak();
        let (mut client, server) = duplex(1024);
        client
            .write_all(&head(&swap("Content-Length", &[length])))
            .await
            .unwrap();
        let drip = tokio::spawn(async move {
            // One byte every 2 s: never idle for long, done after 2 minutes.
            for byte in body_bytes {
                client.write_all(&[byte]).await.unwrap();
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            client
        });
        let mut conn = Conn::new(server);
        let head = RawHead::parse(&conn.read_head().await.unwrap()).unwrap();
        let mut body = Body::new(head.framing().unwrap());
        let started = Instant::now();
        assert!(matches!(
            conn.read_ipp(&mut body).await,
            Err(HttpError::Timeout)
        ));
        assert_eq!(started.elapsed(), ATTRIBUTES_TIMEOUT);
        drip.abort();
    }

    #[tokio::test]
    async fn responses_have_a_length_and_say_when_they_close() {
        let (mut client, server) = duplex(1024);
        let mut conn = Conn::new(server);
        conn.send_continue().await.unwrap();
        conn.respond(200, Some(b"abc"), false).await.unwrap();
        conn.respond(403, None, true).await.unwrap();
        drop(conn);
        let mut got = String::new();
        client.read_to_string(&mut got).await.unwrap();
        assert_eq!(
            got,
            "HTTP/1.1 100 Continue\r\n\r\n\
             HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Type: application/ipp\r\n\r\nabc\
             HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
}
