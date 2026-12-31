//! Reaching an OpenPlay receiver over TLS.

use super::*;

/// Open signaling channel to a receiver.
pub(super) struct Connection {
    pub(super) outgoing: mpsc::Sender<SignalingMessage>,
    pub(super) incoming: mpsc::Receiver<SignalingMessage>,
    /// Fingerprint of the certificate presented on this connection.
    pub(super) fingerprint: String,
}

/// Connects to the first advertised address which proves it is the receiver.
///
/// mDNS reports all addresses of a receiver. A machine with Docker advertises
/// `172.17.0.1` and `172.18.0.1` also, along with the address which other hosts
/// can actually reach. Those two come first, because `sort_by_connectability`
/// ranks all routable IPv4 equally and breaks the tie on numeric value. If we
/// dial only the first address, we reach our *own* Docker bridge and report the
/// receiver as unreachable.
///
/// Trying each address is safe because `tls_config` pins the receiver's
/// certificate fingerprint. Anything else answering on port 7290 fails the
/// handshake and is not mistaken for the receiver. A receiver added by address
/// has no fingerprint to pin, and there the approval code does the checking.
///
/// Each address needs its own timeout. An unreachable bridge address does not
/// refuse the connection, it just drops the packets. With the default TCP
/// timeout the user would watch a spinner for minutes.
pub(super) async fn connect_to_receiver(target: &OpenPlayTarget) -> anyhow::Result<Connection> {
    const PER_ADDRESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    if target.addrs.is_empty() {
        anyhow::bail!("Receiver has no reachable address");
    }

    let mut last_error = None;
    // What answered, but is not the receiver. It says more than a later address
    // that is silent.
    let mut another = None;
    for addr in &target.addrs {
        let url = match Url::parse(&format!("wss://{addr}")) {
            Ok(u) => u,
            Err(e) => {
                warn!(%addr, %e, "Skipping unusable receiver address");
                last_error = Some(format!("{addr}: {e}"));
                continue;
            }
        };

        // When there is nothing to pin, `seen` records which certificate came.
        let (tls_config, seen) = match &target.fingerprint {
            Some(fingerprint) => (
                openplay_crypto::client_config_pinned(fingerprint)
                    .map_err(|e| anyhow::anyhow!("Receiver certificate is not usable: {e}"))?,
                None,
            ),
            None => {
                let (config, seen) = openplay_crypto::client_config_unpinned()?;
                (config, Some(seen))
            }
        };

        let attempt = SignalingClient::new(url, tls_config).connect();
        match tokio::time::timeout(PER_ADDRESS_TIMEOUT, attempt).await {
            Ok(Ok((outgoing, incoming))) => {
                info!(%addr, "Connected to receiver");
                let fingerprint = match &seen {
                    Some(seen) => seen.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    None => target.fingerprint.clone(),
                };
                return Ok(Connection {
                    outgoing,
                    incoming,
                    fingerprint: fingerprint.context("The receiver showed no certificate")?,
                });
            }
            Ok(Err(e)) => {
                info!(%addr, %e, "Receiver did not answer on this address");
                let why = format!("{addr}: {e}");
                if why.contains("fingerprint mismatch") {
                    another = Some(why);
                } else {
                    last_error = Some(why);
                }
            }
            Err(_) => {
                info!(%addr, "Timed out on this address");
                last_error = Some(format!("{addr}: timed out"));
            }
        }
    }

    Err(anyhow::anyhow!(
        "Could not reach the receiver on any advertised address ({})",
        another
            .or(last_error)
            .unwrap_or_else(|| "no addresses tried".to_string())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    use openplay_crypto::CertificateManager;
    use openplay_signaling::{IncomingMessage, SignalingServer};

    /// The sender must reach the receiver even when the first advertised address
    /// is dead. This is the normal case, not a corner case.
    ///
    /// mDNS advertises every interface. With Docker that includes `172.17.0.1` and
    /// `172.18.0.1` along with the real address, and `sort_by_connectability` puts
    /// them first (all three are routable IPv4, so the tie is broken on numeric
    /// value). A sender dialling only `addresses.first()` reached its *own* Docker
    /// bridge and reported the receiver as unreachable. This matches the fact that
    /// OpenPlay was never reported working between two machines.
    ///
    /// Here the dead first address is a closed loopback port, which refuses at once.
    /// A real bridge address drops packets instead, which the per-address timeout
    /// handles. In both cases the second address must win.
    #[tokio::test]
    async fn a_dead_first_address_does_not_stop_the_connection() {
        let cert_dir = tempfile::tempdir().expect("create a temporary data dir");
        let certs =
            CertificateManager::load_or_generate(cert_dir.path()).expect("generate a certificate");
        let fingerprint = certs.fingerprint().to_string();

        let server = SignalingServer::bind(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            certs.server_config().expect("build a ServerConfig"),
        )
        .await
        .expect("bind an ephemeral loopback port");
        let live = server.local_addr().expect("read back the bound port");

        let (inbox_tx, _inbox) = mpsc::channel::<IncomingMessage>(8);
        let server_task = tokio::spawn(server.run(inbox_tx));

        // Nothing listens on loopback port 1, so the connection is refused. It does
        // not even reach the TLS pin check.
        let dead = SocketAddr::from(([127, 0, 0, 1], 1));
        let target = OpenPlayTarget {
            addrs: vec![dead, live],
            fingerprint: Some(fingerprint.clone()),
        };

        let connected = connect_to_receiver(&target)
            .await
            .expect("fall past the dead address and reach the live one");
        drop(connected);
        server_task.abort();
    }

    /// Something that answers with another certificate is told as that, also when a
    /// later address does not answer at all.
    #[tokio::test]
    async fn another_certificate_is_told_and_not_hidden_by_a_later_timeout() {
        let dir = tempfile::tempdir().expect("temp dir");
        let certs = CertificateManager::load_or_generate(dir.path()).expect("a certificate");
        let server = SignalingServer::bind(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            certs.server_config().expect("build a ServerConfig"),
        )
        .await
        .expect("bind an ephemeral loopback port");
        let other = server.local_addr().expect("the bound port");
        let (inbox_tx, _inbox) = mpsc::channel::<IncomingMessage>(8);
        let server_task = tokio::spawn(server.run(inbox_tx));

        let target = OpenPlayTarget {
            addrs: vec![other, SocketAddr::from(([127, 0, 0, 1], 1))],
            fingerprint: Some("ab".repeat(32)),
        };
        let told = connect_to_receiver(&target).await.err().expect("not it");
        server_task.abort();
        assert!(
            told.to_string().contains("fingerprint mismatch"),
            "got: {told}"
        );
    }

    /// When no address is reachable, the error must say what was tried.
    ///
    /// Pinning makes it safe to try many addresses. So the user's error should still
    /// differentiate "nothing answered" from "something answered but it was not the
    /// receiver".
    #[tokio::test]
    async fn every_address_dead_reports_what_was_tried() {
        let certs =
            CertificateManager::load_or_generate(tempfile::tempdir().expect("temp dir").path())
                .expect("generate a certificate");
        let fingerprint = certs.fingerprint().to_string();

        let target = OpenPlayTarget {
            addrs: vec![SocketAddr::from(([127, 0, 0, 1], 1))],
            fingerprint: Some(fingerprint),
        };

        let err = connect_to_receiver(&target)
            .await
            .err()
            .expect("nothing is listening on port 1");
        let msg = err.to_string();
        assert!(
            msg.contains("127.0.0.1:1"),
            "the error should name the address that failed, got: {msg}"
        );
    }
}
