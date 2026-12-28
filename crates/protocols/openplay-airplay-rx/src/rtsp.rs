//! RTSP/1.0 and HTTP/1.1 requests on the AirPlay control connection
//! (UxPlay: `lib/http_request.c` on llhttp, `lib/http_response.c`).
//!
//! [`parse`] takes the bytes read so far and returns a request once one is
//! complete. Everything is bounded: the header block, the number of headers,
//! the body. Bad input is an error that ends the connection, never a panic.

/// Header block (request line and headers) limit.
pub const MAX_HEAD: usize = 8 * 1024;
pub const MAX_HEADERS: usize = 32;
/// The largest body accepted. SETUP and pairing plists are a few hundred
/// bytes; `SET_PARAMETER` with cover art (image/jpeg) is the largest UxPlay
/// takes, and is not used while mirroring.
pub const MAX_BODY: usize = 256 * 1024;

/// One parsed request from the control connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub uri: String,
    /// "RTSP/1.0" or "HTTP/1.1".
    pub protocol: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A header by name, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Body is a binary plist.
    pub fn is_bplist(&self) -> bool {
        self.header("Content-Type")
            .is_some_and(|c| c.contains("application/x-apple-binary-plist"))
    }
}

/// Why the bytes read cannot be a request.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RtspError {
    #[error("header block too large")]
    HeadTooLarge,
    #[error("too many headers")]
    TooManyHeaders,
    #[error("body too large")]
    BodyTooLarge,
    #[error("malformed request")]
    Malformed,
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())
}

/// Parse one request from the front of `buf`: `Ok(None)` if more bytes are
/// needed, else the request and how many bytes it used.
pub fn parse(buf: &[u8]) -> Result<Option<(Request, usize)>, RtspError> {
    let Some(head_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > MAX_HEAD {
            return Err(RtspError::HeadTooLarge);
        }
        return Ok(None);
    };
    if head_end > MAX_HEAD {
        return Err(RtspError::HeadTooLarge);
    }
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| RtspError::Malformed)?;
    let mut lines = head.split("\r\n");
    let line = lines.next().ok_or(RtspError::Malformed)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(uri), Some(protocol), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(RtspError::Malformed);
    };
    if !token(method)
        || !token(uri)
        || !(protocol == "RTSP/1.0" || protocol == "HTTP/1.1" || protocol == "HTTP/1.0")
    {
        return Err(RtspError::Malformed);
    }
    let mut headers = Vec::new();
    for l in lines {
        if headers.len() == MAX_HEADERS {
            return Err(RtspError::TooManyHeaders);
        }
        let (k, v) = l.split_once(':').ok_or(RtspError::Malformed)?;
        if !token(k) || v.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err(RtspError::Malformed);
        }
        headers.push((k.to_string(), v.trim().to_string()));
    }
    let req = Request {
        method: method.to_string(),
        uri: uri.to_string(),
        protocol: protocol.to_string(),
        headers,
        body: Vec::new(),
    };
    let len = match req.header("Content-Length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| RtspError::Malformed)?,
    };
    if len > MAX_BODY {
        return Err(RtspError::BodyTooLarge);
    }
    if req.header("Transfer-Encoding").is_some() {
        return Err(RtspError::Malformed);
    }
    let start = head_end + 4;
    if buf.len() < start + len {
        return Ok(None);
    }
    let mut req = req;
    req.body = buf[start..start + len].to_vec();
    Ok(Some((req, start + len)))
}

/// A response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Close the connection after sending.
    pub close: bool,
}

impl Response {
    /// An empty response with `status`.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            close: false,
        }
    }

    /// An empty 200 response.
    pub fn ok() -> Self {
        Self::new(200)
    }

    /// 470 Connection Authorization Required, and close: UxPlay with
    /// OpenPlay's patch 0003 answers an unverified request this way.
    pub fn refused() -> Self {
        let mut r = Self::new(470);
        r.close = true;
        r
    }

    /// Adds one header.
    pub fn header(mut self, k: &'static str, v: impl Into<String>) -> Self {
        self.headers.push((k, v.into()));
        self
    }

    /// Sets a binary plist body and its `Content-Type`.
    pub fn bplist(self, v: &plist::Value) -> Self {
        let mut r = self.header("Content-Type", "application/x-apple-binary-plist");
        r.body = crate::bplist::to_bytes(v);
        r
    }

    /// Sets a raw body, as `application/octet-stream`.
    pub fn octets(self, body: Vec<u8>) -> Self {
        let mut r = self.header("Content-Type", "application/octet-stream");
        r.body = body;
        r
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            409 => "Conflict",
            451 => "Parameter Not Understood",
            453 => "Not Enough Bandwidth",
            470 => "Connection Authorization Required",
            501 => "Not Implemented",
            _ => "Error",
        }
    }

    /// The wire bytes, with `Server` and the request's `CSeq` (as UxPlay
    /// adds them in `conn_request`).
    pub fn to_bytes(&self, protocol: &str, cseq: Option<&str>) -> Vec<u8> {
        let protocol = if protocol.starts_with("HTTP") {
            protocol
        } else {
            "RTSP/1.0"
        };
        let mut s = format!("{protocol} {} {}\r\n", self.status, self.reason());
        for (k, v) in &self.headers {
            s.push_str(&format!("{k}: {v}\r\n"));
        }
        s.push_str("Server: AirTunes/220.68\r\n");
        if let Some(c) = cseq.filter(|c| c.bytes().all(|b| b.is_ascii_digit()) && c.len() <= 10) {
            s.push_str(&format!("CSeq: {c}\r\n"));
        }
        s.push_str(&format!("Content-Length: {}\r\n\r\n", self.body.len()));
        let mut out = s.into_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{Rng, RngCore, SeedableRng};

    #[test]
    fn a_request_with_a_body() {
        let raw = b"POST /pair-setup-pin RTSP/1.0\r\nContent-Length: 3\r\ncontent-type: application/x-apple-binary-plist\r\nCSeq: 4\r\n\r\nabcGET";
        let (r, used) = parse(raw).unwrap().unwrap();
        assert_eq!(
            (r.method.as_str(), r.uri.as_str()),
            ("POST", "/pair-setup-pin")
        );
        assert_eq!(r.body, b"abc");
        assert!(r.is_bplist());
        assert_eq!(r.header("cseq"), Some("4"));
        assert_eq!(used, raw.len() - 3);
    }

    #[test]
    fn incomplete_requests_wait_for_more() {
        let raw = b"GET /info RTSP/1.0\r\nContent-Length: 10\r\n\r\n12345";
        for n in 0..raw.len() {
            assert_eq!(parse(&raw[..n]), Ok(None), "{n}");
        }
    }

    #[test]
    fn limits() {
        let mut big = b"GET /info RTSP/1.0\r\nX: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD));
        assert_eq!(parse(&big), Err(RtspError::HeadTooLarge));
        let many = format!(
            "GET / RTSP/1.0\r\n{}\r\n",
            "A: b\r\n".repeat(MAX_HEADERS + 1)
        );
        assert_eq!(parse(many.as_bytes()), Err(RtspError::TooManyHeaders));
        let body = format!(
            "POST / RTSP/1.0\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(parse(body.as_bytes()), Err(RtspError::BodyTooLarge));
        for bad in [
            &b"GET /info RTSP/1.0\r\nContent-Length: -1\r\n\r\n"[..],
            b"GET /info RTSP/1.0\r\nContent-Length: 99999999999999999999999\r\n\r\n",
            b"GET /info RTSP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n",
            b"GET /info SIP/2.0\r\n\r\n",
            b"GET  /info RTSP/1.0\r\n\r\n",
            b"GET /info RTSP/1.0\r\nNoColon\r\n\r\n",
            b"GET /info RTSP/1.0\r\nX: a\x00b\r\n\r\n",
            b"\xff\xfe /info RTSP/1.0\r\n\r\n",
        ] {
            assert_eq!(
                parse(bad),
                Err(RtspError::Malformed),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn responses_carry_cseq_and_length() {
        let r = Response::ok()
            .octets(vec![1, 2])
            .to_bytes("RTSP/1.0", Some("7"));
        let s = String::from_utf8_lossy(&r);
        assert!(s.starts_with("RTSP/1.0 200 OK\r\n"));
        assert!(s.contains("CSeq: 7\r\n") && s.contains("Content-Length: 2\r\n"));
        // A CSeq that is not a number is not echoed (no header injection).
        let r = Response::ok().to_bytes("RTSP/1.0", Some("1\r\nX: y"));
        assert!(!String::from_utf8_lossy(&r).contains("X: y"));
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut r = StdRng::seed_from_u64(60);
        let seed =
            b"SETUP rtsp://10.0.0.2/123 RTSP/1.0\r\nCSeq: 3\r\nContent-Length: 4\r\n\r\nabcd";
        for i in 0..50_000 {
            let mut b = if i % 2 == 0 {
                seed.to_vec()
            } else {
                let mut b = vec![0u8; r.gen_range(0..200)];
                r.fill_bytes(&mut b);
                b
            };
            for _ in 0..r.gen_range(0..4) {
                if !b.is_empty() {
                    let at = r.gen_range(0..b.len());
                    b[at] = r.gen();
                }
            }
            if let Ok(Some((_, used))) = parse(&b) {
                assert!(used <= b.len());
            }
        }
    }
}
