//! Reach, the sender's side: one cast to a receiver on another network.
//!
//! EXPERIMENTAL. The user types the ID shown on the receiver, and a relay connects us
//! to whoever holds it. There is no fingerprint to pin, and the relay is not trusted.
//! So this always runs the code exchange, which is bound to the certificate we saw.
//! Nothing remembered is used and nothing is remembered.
//!
//! Only signaling goes through the relay. The video needs a direct way, and there may
//! be none. We then say so and stop. The ID was used, so there is no reconnect either.

use super::connect::{connect_to_receiver, Connection};
use super::*;

use openplay_reach::{ReachClient, ReachError, ReachId, RelayAddress};

/// How long to look for a direct way after the receiver has let us in.
pub(super) const DIRECT_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) const NO_DIRECT: &str =
    "Could not connect directly to the receiver, and the relay does not carry video. \
     Put both computers on the same VPN (such as Tailscale) and add the receiver by its \
     VPN address";

/// Whether a failure is about the connection, as `WebRtcPeer` words it. The same event
/// also reports a broken encoder or decoder, where advice about a VPN is wrong.
pub(super) fn no_way_found(reason: &str) -> bool {
    reason.starts_with("Peer connection")
}

const ID_IS_USED: &str = "A Reach ID works only once. To cast again, ask for a new one";

/// A receiver on another network. Only [`Self::typed`] makes one, so an unpinned
/// connection through a relay always starts with somebody typing an ID.
#[derive(Debug, Clone)]
pub struct ReachTarget {
    relay: RelayAddress,
    id: ReachId,
    stun: Option<String>,
}

impl ReachTarget {
    /// Checks what the user typed, before anything goes over the network. The error is
    /// for the user. `stun` may be empty, and then no STUN server is contacted.
    pub fn typed(relay: &str, id: &str, stun: &str) -> Result<Self, String> {
        if relay.trim().is_empty() {
            return Err("Type the address of the relay".to_string());
        }
        Ok(Self {
            relay: relay.parse().map_err(|e: ReachError| e.to_string())?,
            id: id
                .parse()
                .map_err(|e: openplay_reach::InvalidReachId| e.to_string())?,
            stun: openplay_common::stun_uri(stun).map_err(|e| format!("STUN server {e}"))?,
        })
    }

    async fn connect(&self) -> anyhow::Result<Connection> {
        let relay = self.relay.clone();
        // Reads the computer's trusted certificates, from disk.
        let client = tokio::task::spawn_blocking(move || ReachClient::new(relay)).await??;
        let pipe = client.connect(&self.id).await?;
        info!("Connected through the relay");
        let (tls_config, seen) = openplay_crypto::client_config_unpinned()?;
        let (outgoing, incoming) = SignalingClient::connect_over(pipe, tls_config).await?;
        let fingerprint = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(Connection {
            outgoing,
            incoming,
            fingerprint: fingerprint.context("The receiver showed no certificate")?,
        })
    }
}

/// The way to an OpenPlay receiver.
#[derive(Debug, Clone)]
pub enum CastRoute {
    /// By address, on this network or a VPN.
    Direct(OpenPlayTarget),
    /// Through a relay, with an ID.
    Reach(ReachTarget),
}

impl From<OpenPlayTarget> for CastRoute {
    fn from(target: OpenPlayTarget) -> Self {
        Self::Direct(target)
    }
}

impl From<ReachTarget> for CastRoute {
    fn from(target: ReachTarget) -> Self {
        Self::Reach(target)
    }
}

impl CastRoute {
    /// Whether this cast goes through a relay.
    pub fn is_reach(&self) -> bool {
        matches!(self, Self::Reach(_))
    }

    /// The STUN server to use. A direct cast has none: it would tell a third party
    /// that a cast is going on.
    pub(super) fn stun(&self) -> Option<&str> {
        match self {
            Self::Direct(_) => None,
            Self::Reach(target) => target.stun.as_deref(),
        }
    }

    pub(super) async fn connect(&self) -> anyhow::Result<Connection> {
        match self {
            Self::Direct(target) => connect_to_receiver(target).await,
            Self::Reach(target) => target.connect().await,
        }
    }

    /// Makes every end of a Reach cast the last one, since its ID is used up. A direct
    /// cast is left as it is and may reconnect.
    pub(super) fn last_word(
        &self,
        outcome: anyhow::Result<SessionOutcome>,
    ) -> anyhow::Result<SessionOutcome> {
        if !self.is_reach() {
            return outcome;
        }
        let reason = match outcome {
            Ok(SessionOutcome::Ended | SessionOutcome::NotReached(_)) => return outcome,
            Ok(
                SessionOutcome::NotStarted(reason)
                | SessionOutcome::Lost(reason)
                | SessionOutcome::LostEarly(reason),
            ) => reason,
            Err(e) if e.to_string().contains("stopped by user") => return Err(e),
            Err(e) => e.to_string(),
        };
        Err(anyhow::anyhow!("{reason}. {ID_IS_USED}"))
    }
}

#[cfg(test)]
mod tests;
