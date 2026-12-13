//! A minimal HTTP/1.1 client for device descriptions and SOAP calls.
//!
//! Only `http://` to an IP literal: renderers on a LAN announce themselves by
//! address, and refusing host names means a device can never make us resolve or
//! reach a name of its choosing. Every request has an overall deadline and every
//! response a size cap.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::{Host, Url};

use crate::DlnaError;

#[derive(Debug)]
pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The socket address of an `http://<ip>[:port]/...` URL. Anything else is refused.
pub(crate) fn socket_addr(url: &Url) -> Result<SocketAddr, DlnaError> {
    if url.scheme() != "http" {
        return Err(DlnaError::Url(format!(
            "scheme {} is not http",
            url.scheme()
        )));
    }
    let ip = match url.host() {
        Some(Host::Ipv4(ip)) => ip.into(),
        Some(Host::Ipv6(ip)) => ip.into(),
        _ => return Err(DlnaError::Url("host is not an IP address".into())),
    };
    Ok(SocketAddr::new(ip, url.port().unwrap_or(80)))
}

/// Sends one request with `Connection: close` and reads the whole response.
pub(crate) async fn request(
    method: &str,
    url: &Url,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    max_response: usize,
    timeout: Duration,
) -> Result<Response, DlnaError> {
    let addr = socket_addr(url)?;
    let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
    // A line break in any of these would split the request in two. The url crate
    // strips them while parsing and our header values are built here, but this is
    // the one thing that must never happen, so check rather than trust.
    let has_break = |s: &str| s.contains(['\r', '\n']);
    if has_break(target)
        || extra_headers
            .iter()
            .any(|(k, v)| has_break(k) || has_break(v))
    {
        return Err(DlnaError::Http(
            "refusing a line break in the request head".into(),
        ));
    }
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\nUser-Agent: OpenPlay DLNA/1.0\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let exchange = async {
        let mut stream = TcpStream::connect(addr).await?;
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(body).await?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > max_response {
                return Err(DlnaError::TooLarge);
            }
            if is_complete(&buf) {
                break;
            }
        }
        parse_response(&buf)
    };
    tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| DlnaError::Timeout)?
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// True once a response with a `Content-Length` has all of its body. Without
/// one the body runs to the end of the connection.
fn is_complete(buf: &[u8]) -> bool {
    let Some(end) = header_end(buf) else {
        return false;
    };
    let (_, headers) = parse_head(&buf[..end]).unwrap_or_default();
    if header(&headers, "transfer-encoding").is_some() {
        return false;
    }
    match header(&headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok()) {
        Some(len) => buf.len() >= end + len,
        None => false,
    }
}

fn parse_head(head: &[u8]) -> Option<(u16, Vec<(String, String)>)> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let status = parts.next()?.parse().ok()?;
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Some((status, headers))
}

pub(crate) fn parse_response(buf: &[u8]) -> Result<Response, DlnaError> {
    let end = header_end(buf).ok_or_else(|| DlnaError::Http("incomplete response".into()))?;
    let (status, headers) =
        parse_head(&buf[..end]).ok_or_else(|| DlnaError::Http("bad status line".into()))?;
    let rest = &buf[end..];
    let chunked = header(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        dechunk(rest)?
    } else if let Some(len) = header(&headers, "content-length") {
        let len: usize = len
            .trim()
            .parse()
            .map_err(|_| DlnaError::Http("bad Content-Length".into()))?;
        rest.get(..len)
            .ok_or_else(|| DlnaError::Http("body shorter than Content-Length".into()))?
            .to_vec()
    } else {
        rest.to_vec()
    };
    Ok(Response { status, body })
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>, DlnaError> {
    let bad = || DlnaError::Http("bad chunked body".into());
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n").ok_or_else(bad)?;
        let line = std::str::from_utf8(&data[..line_end]).map_err(|_| bad())?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| bad())?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        let chunk = data.get(..size).ok_or_else(bad)?;
        out.extend_from_slice(chunk);
        data = data.get(size + 2..).ok_or_else(bad)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_length_and_chunked_bodies() {
        let r = parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA").unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, b"hello");

        let r = parse_response(
            b"HTTP/1.1 500 Internal Server Error\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(r.status, 500);
        assert_eq!(r.body, b"abcde");
    }

    #[test]
    fn refuses_short_bodies_and_garbage() {
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nhi").is_err());
        assert!(parse_response(b"RTSP/1.0 200 OK\r\n\r\n").is_err());
        assert!(
            parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n").is_err()
        );
    }

    #[test]
    fn only_http_to_an_ip_literal() {
        assert!(socket_addr(&Url::parse("http://192.168.1.5:49152/d.xml").unwrap()).is_ok());
        assert!(socket_addr(&Url::parse("http://[fe80::1]/d.xml").unwrap()).is_ok());
        assert!(socket_addr(&Url::parse("http://tv.local/d.xml").unwrap()).is_err());
        assert!(socket_addr(&Url::parse("https://192.168.1.5/d.xml").unwrap()).is_err());
        assert!(socket_addr(&Url::parse("file:///etc/passwd").unwrap()).is_err());
    }
}
