//! SSDP search for MediaRenderers (UPnP Device Architecture 1.0, section 1.2.2).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use tokio::net::UdpSocket;
use tracing::{debug, warn};
use url::Url;

use crate::description::{fetch_renderer, Renderer};
use crate::http::socket_addr;

/// The search target for a MediaRenderer. Devices of later versions must still
/// answer a search for version 1.
pub const MEDIA_RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

const RENDERER_PREFIX: &str = "urn:schemas-upnp-org:device:MediaRenderer:";
const SSDP_GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
/// UDA 1.0: "The TTL for the IP packet should default to 4".
const SSDP_TTL: u32 = 4;
/// Replies counted per search, so a flood on the LAN cannot grow our memory.
const MAX_REPLIES: usize = 64;
const MAX_DATAGRAM: usize = 2048;

/// One parsed search reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsdpResponse {
    pub location: Url,
    pub st: String,
    pub usn: Option<String>,
}

/// The M-SEARCH request for `st`. `mx` is clamped to UDA's 1–120 seconds.
pub fn m_search(st: &str, mx: u8) -> String {
    let mx = mx.clamp(1, 120);
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: {mx}\r\nST: {st}\r\n\r\n"
    )
}

/// Parses a unicast search reply. Returns `None` for anything that is not a
/// `200` from a MediaRenderer with an `http` LOCATION.
pub fn parse_search_response(datagram: &[u8]) -> Option<SsdpResponse> {
    let text = std::str::from_utf8(datagram).ok()?;
    let mut lines = text.split("\r\n");
    let status = lines.next()?;
    let mut parts = status.split_whitespace();
    if !parts.next()?.starts_with("HTTP/1.") || parts.next()? != "200" {
        return None;
    }
    let (mut location, mut st, mut usn) = (None, None, None);
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim().to_ascii_uppercase().as_str() {
            "LOCATION" => location = Some(v),
            "ST" => st = Some(v.to_string()),
            "USN" => usn = Some(v.to_string()),
            _ => {}
        }
    }
    let st = st?;
    if !st.starts_with(RENDERER_PREFIX) {
        return None;
    }
    let location = Url::parse(location?).ok()?;
    if location.scheme() != "http" {
        return None;
    }
    Some(SsdpResponse { location, st, usn })
}

/// Multicasts an M-SEARCH and collects replies for `wait`. Each reply comes with
/// the address it actually came from.
pub async fn search(wait: Duration) -> std::io::Result<Vec<(SsdpResponse, IpAddr)>> {
    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?;
    socket.set_multicast_ttl_v4(SSDP_TTL)?;
    let mx = wait.as_secs().clamp(1, 5) as u8;
    let request = m_search(MEDIA_RENDERER, mx);
    // UDP can be lost; UDA suggests sending more than once.
    for _ in 0..2 {
        socket.send_to(request.as_bytes(), SSDP_GROUP).await?;
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut buf = [0u8; MAX_DATAGRAM];
    let deadline = tokio::time::Instant::now() + wait;
    while out.len() < MAX_REPLIES {
        let recv = tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await;
        let Ok(Ok((n, from))) = recv else {
            break;
        };
        if let Some(reply) = parse_search_response(&buf[..n]) {
            if seen.insert(reply.location.clone()) {
                out.push((reply, from.ip()));
            }
        }
    }
    Ok(out)
}

/// The LOCATION must point at the host that sent the reply. Otherwise any host
/// on the LAN could make us fetch a URL of its choosing, anywhere.
fn location_matches_sender(reply: &SsdpResponse, from: IpAddr) -> bool {
    socket_addr(&reply.location).is_ok_and(|a| a.ip() == from)
}

/// Searches, then fetches and parses each renderer's description. Devices that
/// fail any check are skipped and logged at debug level.
pub async fn discover_renderers(wait: Duration) -> Vec<Renderer> {
    let replies = match search(wait).await {
        Ok(r) => r,
        Err(e) => {
            warn!("SSDP search failed: {e}");
            return Vec::new();
        }
    };
    let mut renderers: Vec<Renderer> = Vec::new();
    for (reply, from) in replies {
        if !location_matches_sender(&reply, from) {
            debug!("SSDP reply from {from} names another host; ignored");
            continue;
        }
        match fetch_renderer(reply.location).await {
            Ok(r) if renderers.iter().any(|x| x.udn == r.udn) => {}
            Ok(r) => renderers.push(r),
            Err(e) => debug!("renderer at {from} skipped: {e}"),
        }
    }
    renderers
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "HTTP/1.1 200 OK\r\n\
CACHE-CONTROL: max-age=1800\r\n\
EXT:\r\n\
location: http://192.168.1.40:9197/dmr\r\n\
SERVER: Linux/4.1 UPnP/1.0 TV/1.0\r\n\
ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\
USN: uuid:0a1b2c3d-0000-1000-8000-aabbccddeeff::urn:schemas-upnp-org:device:MediaRenderer:1\r\n\
\r\n";

    #[test]
    fn m_search_has_the_uda_headers() {
        let m = m_search(MEDIA_RENDERER, 0);
        assert!(m.starts_with("M-SEARCH * HTTP/1.1\r\n"));
        assert!(m.contains("HOST: 239.255.255.250:1900\r\n"));
        assert!(m.contains("MAN: \"ssdp:discover\"\r\n"));
        assert!(m.contains("MX: 1\r\n"), "MX clamps up to 1");
        assert!(m.contains("ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n"));
        assert!(m.ends_with("\r\n\r\n"));
    }

    #[test]
    fn parses_a_reply_with_any_header_case() {
        let r = parse_search_response(REPLY.as_bytes()).unwrap();
        assert_eq!(r.location.as_str(), "http://192.168.1.40:9197/dmr");
        assert_eq!(r.st, MEDIA_RENDERER);
        assert!(r.usn.unwrap().starts_with("uuid:0a1b2c3d"));
    }

    #[test]
    fn ignores_other_devices_errors_and_bad_locations() {
        let other = REPLY.replace("device:MediaRenderer:1", "device:MediaServer:1");
        assert!(parse_search_response(other.as_bytes()).is_none());
        let not_ok = REPLY.replace("200 OK", "404 Not Found");
        assert!(parse_search_response(not_ok.as_bytes()).is_none());
        let file = REPLY.replace("http://192.168.1.40:9197/dmr", "file:///etc/passwd");
        assert!(parse_search_response(file.as_bytes()).is_none());
        let no_location = REPLY.replace("location: http://192.168.1.40:9197/dmr\r\n", "");
        assert!(parse_search_response(no_location.as_bytes()).is_none());
        assert!(parse_search_response(b"\xff\xfe garbage").is_none());
    }

    #[test]
    fn location_must_be_the_sender() {
        let r = parse_search_response(REPLY.as_bytes()).unwrap();
        assert!(location_matches_sender(&r, "192.168.1.40".parse().unwrap()));
        assert!(!location_matches_sender(
            &r,
            "192.168.1.41".parse().unwrap()
        ));
    }
}
