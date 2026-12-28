//! A small RTSP/1.0 client for RAOP's control connection.
//!
//! RTSP (RFC 2326) looks like HTTP: a request line, headers, an empty line, and
//! a body sized by `Content-Length`. The headers every request carries are
//! those of [nto] 5.1 and [owntone] `raop_add_headers`: `CSeq`, `User-Agent`,
//! `Client-Instance`, `DACP-ID`, `Active-Remote`, and `Session` once SETUP has
//! given one.
//!
//! [nto]: super
//! [owntone]: super

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::AirPlayError;

/// Most header bytes we read for one message.
const MAX_HEAD: usize = 16 * 1024;
/// Largest body we accept. RAOP replies carry at most a short text or plist.
const MAX_BODY: usize = 64 * 1024;

/// One RTSP message as read off the wire: request or response.
#[derive(Debug, Clone)]
pub struct RtspMessage {
    /// `RTSP/1.0 200 OK`, or `ANNOUNCE rtsp://... RTSP/1.0`.
    pub first_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RtspMessage {
    /// The first header with this name, compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Status code of a response, `None` for a request or a bad status line.
    pub fn status_code(&self) -> Option<u16> {
        let mut parts = self.first_line.split_whitespace();
        if !parts.next()?.starts_with("RTSP/") {
            return None;
        }
        parts.next()?.parse().ok()
    }
}

/// Reads one RTSP message. `Ok(None)` if the peer closed before sending one.
pub async fn read_message<R: AsyncBufRead + Unpin>(
    r: &mut R,
) -> Result<Option<RtspMessage>, AirPlayError> {
    let mut head = 0usize;
    let mut first_line = String::new();
    loop {
        first_line.clear();
        if r.read_line(&mut first_line).await? == 0 {
            return Ok(None);
        }
        head += first_line.len();
        // Some servers put an empty line between messages; skip it.
        if !first_line.trim().is_empty() {
            break;
        }
        if head > MAX_HEAD {
            return Err(AirPlayError::Raop("RTSP header too long".into()));
        }
    }
    let first_line = first_line.trim_end().to_string();

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await? == 0 {
            return Err(AirPlayError::Raop(
                "RTSP connection closed in headers".into(),
            ));
        }
        head += line.len();
        if head > MAX_HEAD {
            return Err(AirPlayError::Raop("RTSP header too long".into()));
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    let len = match headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
    {
        Some((_, v)) => v
            .parse::<usize>()
            .map_err(|_| AirPlayError::Raop(format!("bad Content-Length: {v}")))?,
        None => 0,
    };
    if len > MAX_BODY {
        return Err(AirPlayError::Raop(format!("RTSP body too large: {len}")));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(Some(RtspMessage {
        first_line,
        headers,
        body,
    }))
}

/// Ports from a SETUP reply's `Transport` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransportPorts {
    /// Where audio goes.
    pub server: u16,
    /// Where sync packets go, and where retransmit requests come from.
    pub control: u16,
    /// The receiver's timing port. 0 if it did not say; it then finds ours.
    pub timing: u16,
}

/// Reads `server_port`, `control_port` and `timing_port` from a `Transport`
/// value such as [nto]'s
/// `RTP/AVP/UDP;unicast;mode=record;server_port=53561;control_port=63379;timing_port=50607`.
///
/// Server and control ports are required, the timing port is not; that is
/// [libraop] `raopcl_analyse_setup` and [owntone] (`server_port == 0 ||
/// control_port == 0` fails; it notes Apple TV 4 sends `timing_port=0`).
///
/// [nto]: super
/// [libraop]: super
/// [owntone]: super
pub fn parse_transport(value: &str) -> Result<TransportPorts, AirPlayError> {
    let mut ports = TransportPorts::default();
    for part in value.split(';') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let slot = match k.trim() {
            "server_port" => &mut ports.server,
            "control_port" => &mut ports.control,
            "timing_port" => &mut ports.timing,
            _ => continue,
        };
        *slot = v
            .trim()
            .parse()
            .map_err(|_| AirPlayError::Raop(format!("bad port in Transport: {part}")))?;
    }
    if ports.server == 0 || ports.control == 0 {
        return Err(AirPlayError::Raop(format!(
            "SETUP reply has no server or control port: {value}"
        )));
    }
    Ok(ports)
}

/// Removes anything that could end a header line or start another.
fn header_safe(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

/// The sender's side of the RTSP control connection.
pub struct RtspClient {
    stream: BufReader<TcpStream>,
    cseq: u32,
    user_agent: String,
    /// 64-bit id, hex. [owntone] sends the same value as `Client-Instance` and
    /// `DACP-ID`.
    ///
    /// [owntone]: super
    client_instance: String,
    /// 32-bit unsigned decimal: [owntone] notes a device that cannot take more.
    ///
    /// [owntone]: super
    active_remote: String,
    session: Option<String>,
}

impl RtspClient {
    pub fn new(stream: TcpStream, client_instance: u64, active_remote: u32) -> Self {
        Self {
            stream: BufReader::new(stream),
            cseq: 1,
            user_agent: format!("OpenPlay/{}", env!("CARGO_PKG_VERSION")),
            client_instance: format!("{client_instance:016X}"),
            active_remote: active_remote.to_string(),
            session: None,
        }
    }

    /// The local address of the connection, for the SDP and the session URL.
    pub fn local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.stream.get_ref().local_addr()
    }

    /// Keeps the `Session` id from a SETUP reply. `Session: 1;timeout=60`
    /// (RFC 2326 12.37) becomes `1`.
    pub fn set_session(&mut self, value: &str) {
        let id = value.split(';').next().unwrap_or("").trim();
        self.session = (!id.is_empty()).then(|| header_safe(id));
    }

    /// Sends one request and reads its reply. A reply other than 2xx is an
    /// [`AirPlayError::HttpStatus`] carrying the code.
    pub async fn request(
        &mut self,
        method: &'static str,
        uri: &str,
        extra_headers: &[(&str, &str)],
        body: Option<(&str, &[u8])>,
    ) -> Result<RtspMessage, AirPlayError> {
        let mut req = format!("{method} {uri} RTSP/1.0\r\nCSeq: {}\r\n", self.cseq);
        self.cseq += 1;
        req += &format!("User-Agent: {}\r\n", self.user_agent);
        req += &format!("Client-Instance: {}\r\n", self.client_instance);
        req += &format!("DACP-ID: {}\r\n", self.client_instance);
        req += &format!("Active-Remote: {}\r\n", self.active_remote);
        if let Some(session) = &self.session {
            req += &format!("Session: {session}\r\n");
        }
        for (k, v) in extra_headers {
            req += &format!("{k}: {}\r\n", header_safe(v));
        }
        let bytes = match body {
            Some((content_type, data)) => {
                req += &format!(
                    "Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
                    data.len()
                );
                let mut b = req.into_bytes();
                b.extend_from_slice(data);
                b
            }
            None => {
                req += "\r\n";
                req.into_bytes()
            }
        };
        self.stream.get_mut().write_all(&bytes).await?;

        let reply = read_message(&mut self.stream)
            .await?
            .ok_or(AirPlayError::Raop(format!(
                "receiver closed the connection after {method}"
            )))?;
        match reply.status_code() {
            Some(code) if (200..300).contains(&code) => Ok(reply),
            Some(code) => Err(AirPlayError::HttpStatus {
                request: method,
                code,
                status_line: reply.first_line,
            }),
            None => Err(AirPlayError::Raop(format!(
                "bad RTSP status line after {method}: {}",
                reply.first_line
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_from_nto_example() {
        let p = parse_transport(
            "RTP/AVP/UDP;unicast;mode=record;server_port=53561;control_port=63379;timing_port=50607",
        )
        .unwrap();
        assert_eq!(
            p,
            TransportPorts {
                server: 53561,
                control: 63379,
                timing: 50607
            }
        );
    }

    #[test]
    fn transport_without_timing_port_is_fine() {
        let p = parse_transport("RTP/AVP/UDP;unicast;server_port=1;control_port=2").unwrap();
        assert_eq!(p.timing, 0);
    }

    #[test]
    fn transport_without_server_port_fails() {
        assert!(parse_transport("RTP/AVP/UDP;unicast;control_port=2;timing_port=3").is_err());
        assert!(parse_transport("RTP/AVP/UDP;server_port=x;control_port=2").is_err());
    }

    #[tokio::test]
    async fn reads_response_with_body() {
        let raw =
            b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nContent-Length: 5\r\nAudio-Latency: 2205\r\n\r\nhello";
        let mut r = BufReader::new(&raw[..]);
        let m = read_message(&mut r).await.unwrap().unwrap();
        assert_eq!(m.status_code(), Some(200));
        assert_eq!(m.header("audio-latency"), Some("2205"));
        assert_eq!(m.body, b"hello");
        assert!(read_message(&mut r).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn refuses_huge_body() {
        let raw = b"RTSP/1.0 200 OK\r\nContent-Length: 99999999\r\n\r\n";
        let mut r = BufReader::new(&raw[..]);
        assert!(read_message(&mut r).await.is_err());
    }

    #[test]
    fn header_values_cannot_inject_lines() {
        assert_eq!(header_safe("a\r\nEvil: 1"), "aEvil: 1");
    }
}
