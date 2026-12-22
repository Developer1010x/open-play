//! The client side: park as a receiver, connect as a sender.

use crate::message::{
    web_socket_config, ConnectRequest, Refusal, RelayMessage, CONNECT_PATH, MAX_FRAME_BYTES,
    MAX_ID_TTL, PARK_PATH, PING_INTERVAL,
};
use crate::stream::Socket;
use crate::{ReachId, RelayStream};
use futures_util::{SinkExt, StreamExt};
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, RootCertStore};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::Connector;
use url::{Host, Url};

/// Time for the relay to accept the connection and give its first answer. That
/// answer is late on purpose when an ID is refused.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);

/// A parked receiver hears a ping every [`PING_INTERVAL`]. After this much silence
/// the relay is gone, and the ID on the screen is useless.
const SILENCE_LIMIT: Duration = PING_INTERVAL.saturating_mul(3);

/// What can go wrong at the relay. The texts are meant for the user.
#[derive(Debug, thiserror::Error)]
pub enum ReachError {
    #[error("Not a relay address: {0}")]
    BadAddress(&'static str),

    #[error("This computer has no trusted certificates, so the relay cannot be checked")]
    NoTrustedCertificates,

    #[error("Could not reach the relay: {0}")]
    Unreachable(String),

    #[error("The relay did not answer in time")]
    Timeout,

    /// Wrong, used or expired ID. The relay does not say which.
    #[error("The relay knows no such ID. It may be used or expired, ask for a new one")]
    UnknownId,

    #[error("The relay takes no more connections right now. Try again in a few minutes")]
    Busy,

    /// Nobody used the ID in time. Park again to get a new one.
    #[error("The ID has expired")]
    Expired,

    #[error("The relay closed the connection")]
    Closed,

    #[error("The relay sent something unexpected")]
    Protocol,
}

impl From<Refusal> for ReachError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::No => Self::UnknownId,
            Refusal::Busy => Self::Busy,
            Refusal::Expired => Self::Expired,
        }
    }
}

/// The address of a relay, as the user typed it: `relay.example.org`, with
/// `wss://` in front or a port behind if wanted.
///
/// Always `wss://`. Plain `ws://` is accepted only for a loopback IP address,
/// which is for tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayAddress(Url);

impl FromStr for RelayAddress {
    type Err = ReachError;

    fn from_str(text: &str) -> Result<Self, ReachError> {
        let text = text.trim();
        let url = if text.contains("://") {
            Url::parse(text)
        } else {
            Url::parse(&format!("wss://{text}"))
        }
        .map_err(|_| ReachError::BadAddress("it cannot be read"))?;

        // By address, not by name: what "localhost" means is up to the system.
        let loopback = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(_)) => false,
            None => return Err(ReachError::BadAddress("the name is missing")),
        };
        match url.scheme() {
            "wss" => {}
            "ws" if loopback => {}
            _ => return Err(ReachError::BadAddress("it must start with wss://")),
        }
        let extras = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/";
        if extras {
            return Err(ReachError::BadAddress("only a name and a port are allowed"));
        }
        Ok(Self(url))
    }
}

impl std::fmt::Display for RelayAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.as_str().trim_end_matches('/').fmt(f)
    }
}

/// Talks to one relay. Cheap to clone.
#[derive(Clone)]
pub struct ReachClient {
    relay: RelayAddress,
    connector: Connector,
}

impl ReachClient {
    /// The relay's certificate is checked against the certificates this computer
    /// trusts, like a browser does. Reads them from disk, so it blocks for a moment.
    pub fn new(relay: RelayAddress) -> Result<Self, ReachError> {
        if relay.0.scheme() == "ws" {
            return Ok(Self {
                relay,
                connector: Connector::Plain,
            });
        }
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self::with_roots(relay, roots)
    }

    /// Trusts `roots` only, instead of what the computer trusts.
    pub fn with_roots(relay: RelayAddress, roots: RootCertStore) -> Result<Self, ReachError> {
        if roots.is_empty() {
            return Err(ReachError::NoTrustedCertificates);
        }
        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| ReachError::Unreachable(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = match relay.0.scheme() {
            "ws" => Connector::Plain,
            _ => Connector::Rustls(Arc::new(config)),
        };
        Ok(Self { relay, connector })
    }

    /// Receiver: asks for an ID and waits there for one sender.
    pub async fn park(&self) -> Result<Parked, ReachError> {
        let asking = async {
            let mut ws = self.open(PARK_PATH).await?;
            match next_message(&mut ws).await? {
                // A huge number would overflow whoever adds it to the time of day.
                RelayMessage::Parked { ttl_secs, .. } if ttl_secs > MAX_ID_TTL.as_secs() => {
                    Err(ReachError::Protocol)
                }
                RelayMessage::Parked { id, ttl_secs } => Ok(Parked {
                    ws,
                    id: id.parse().map_err(|_| ReachError::Protocol)?,
                    ttl: Duration::from_secs(ttl_secs),
                }),
                RelayMessage::Error(refusal) => Err(refusal.into()),
                RelayMessage::Paired(_) => Err(ReachError::Protocol),
            }
        };
        timeout(ANSWER_TIMEOUT, asking)
            .await
            .map_err(|_| ReachError::Timeout)?
    }

    /// Sender: uses an ID. This consumes it, whatever happens later.
    ///
    /// The result is a pipe to *somebody*. Only the code exchange shows that it is
    /// the right receiver.
    pub async fn connect(&self, id: &ReachId) -> Result<RelayStream, ReachError> {
        let asking = async {
            let mut ws = self.open(CONNECT_PATH).await?;
            let request = ConnectRequest { id: id.to_text() };
            let json = serde_json::to_string(&request).map_err(|_| ReachError::Protocol)?;
            ws.send(Message::Text(json))
                .await
                .map_err(|_| ReachError::Closed)?;
            match next_message(&mut ws).await? {
                RelayMessage::Paired(true) => Ok(RelayStream::new(ws)),
                RelayMessage::Error(refusal) => Err(refusal.into()),
                _ => Err(ReachError::Protocol),
            }
        };
        timeout(ANSWER_TIMEOUT, asking)
            .await
            .map_err(|_| ReachError::Timeout)?
    }

    async fn open(&self, path: &str) -> Result<Socket, ReachError> {
        let mut url = self.relay.0.clone();
        url.set_path(path);
        tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            Some(web_socket_config(MAX_FRAME_BYTES)),
            true, // no Nagle: handshakes are many small writes
            Some(self.connector.clone()),
        )
        .await
        .map(|(ws, _response)| ws)
        .map_err(|e| ReachError::Unreachable(e.to_string()))
    }
}

/// A receiver waiting at the relay. Dropping it makes the ID invalid.
///
/// Call [`Self::paired`] at once and keep polling it. Only then are the pings of the
/// relay answered, and it drops a receiver which does not answer.
pub struct Parked {
    ws: Socket,
    id: ReachId,
    ttl: Duration,
}

impl Parked {
    /// The ID to show on the screen.
    pub fn id(&self) -> &ReachId {
        &self.id
    }

    /// How long the ID is valid, from the moment of parking. At most [`MAX_ID_TTL`].
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Waits for the sender. The ID is used up when this returns, in every case, so
    /// park again for the next sender.
    ///
    /// Gives [`ReachError::Expired`] when the time is over.
    pub async fn paired(mut self) -> Result<RelayStream, ReachError> {
        match next_message(&mut self.ws).await? {
            RelayMessage::Paired(true) => Ok(RelayStream::new(self.ws)),
            RelayMessage::Error(refusal) => Err(refusal.into()),
            _ => Err(ReachError::Protocol),
        }
    }
}

/// The next control message. The pings in between show that the relay is alive.
async fn next_message(ws: &mut Socket) -> Result<RelayMessage, ReachError> {
    loop {
        match timeout(SILENCE_LIMIT, ws.next()).await {
            Ok(Some(Ok(Message::Text(json)))) => {
                return serde_json::from_str(&json).map_err(|_| ReachError::Protocol)
            }
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
            Ok(Some(Ok(Message::Close(_))) | Some(Err(_)) | None) => {
                return Err(ReachError::Closed)
            }
            Ok(Some(Ok(_))) => return Err(ReachError::Protocol),
            Err(_) => return Err(ReachError::Closed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_address_is_wss_unless_it_is_a_loopback_ip() {
        for (typed, shown) in [
            ("relay.example.org", "wss://relay.example.org"),
            (" relay.example.org:8443 ", "wss://relay.example.org:8443"),
            ("wss://relay.example.org/", "wss://relay.example.org"),
            ("ws://127.0.0.1:9000", "ws://127.0.0.1:9000"),
            ("ws://[::1]:9000", "ws://[::1]:9000"),
        ] {
            let address: RelayAddress = typed.parse().expect(typed);
            assert_eq!(address.to_string(), shown);
        }
        for bad in [
            "",
            "ws://relay.example.org",
            "ws://localhost:9000",
            "ws://192.168.1.4:9000",
            "ws://127.0.0.1.example.org",
            "https://relay.example.org",
            "wss://user:secret@relay.example.org",
            "wss://relay.example.org/park",
            "wss://relay.example.org?x=1",
        ] {
            assert!(bad.parse::<RelayAddress>().is_err(), "{bad}");
        }
    }

    #[test]
    fn without_trusted_certificates_there_is_no_client() {
        let relay = "wss://relay.example.org".parse().unwrap();
        assert!(matches!(
            ReachClient::with_roots(relay, RootCertStore::empty()),
            Err(ReachError::NoTrustedCertificates)
        ));
    }
}
