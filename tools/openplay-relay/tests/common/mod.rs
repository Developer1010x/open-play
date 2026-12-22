//! A relay and an OpenPlay receiver, both in this process on 127.0.0.1.

#![allow(dead_code)] // each test file is its own program and uses a part of this

use openplay_crypto::CertificateManager;
use openplay_reach::{ReachClient, ReachId};
use openplay_relay::{RelayConfig, RelayHandle, RelayServer, Stats};
use openplay_signaling::{IncomingMessage, SignalingServer, StreamFeed};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// Limit for every wait. Loopback needs milliseconds, this is for slow CI runners.
pub const STEP: Duration = Duration::from_secs(10);

pub fn loopback() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

pub struct TestRelay {
    pub addr: SocketAddr,
    pub handle: RelayHandle,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl TestRelay {
    pub async fn start(change: impl FnOnce(&mut RelayConfig)) -> Self {
        let mut config = RelayConfig {
            refusal_delay: Duration::from_millis(50),
            ..RelayConfig::default()
        };
        change(&mut config);
        let server = RelayServer::bind(loopback(), None, config)
            .await
            .expect("bind the relay");
        let addr = server.local_addr().expect("read the bound port");
        let handle = server.handle();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            addr,
            handle,
            stop,
            task,
        }
    }

    pub fn client(&self) -> ReachClient {
        let address = format!("ws://{}", self.addr).parse().expect("an address");
        ReachClient::new(address).expect("a client for a loopback relay")
    }

    pub async fn stop(self) {
        let _ = self.stop.send(());
        timeout(STEP, self.task)
            .await
            .expect("the relay did not stop")
            .expect("the relay panicked");
    }

    /// Waits until the counters are as wanted.
    pub async fn wait_for(&self, what: &str, wanted: impl Fn(&Stats) -> bool) {
        let waiting = async {
            while !wanted(&self.handle.stats()) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        if timeout(STEP, waiting).await.is_err() {
            panic!("{what}: {:?}", self.handle.stats());
        }
    }
}

pub struct Receiver {
    pub certs: CertificateManager,
    pub feed: StreamFeed,
    pub inbox: mpsc::Receiver<IncomingMessage>,
}

impl Receiver {
    pub async fn start(change: impl FnOnce(SignalingServer) -> SignalingServer) -> Self {
        let dir = tempfile::tempdir().expect("a temporary data dir");
        let certs = CertificateManager::load_or_generate(dir.path()).expect("a certificate");
        let tls = certs.server_config().expect("a ServerConfig");
        let server = SignalingServer::bind(loopback(), tls)
            .await
            .expect("bind the receiver");
        let mut server = change(server);
        let feed = server.stream_feed();
        let (inbox_tx, inbox) = mpsc::channel(32);
        tokio::spawn(server.run(inbox_tx));
        Self { certs, feed, inbox }
    }

    /// Parks at the relay, and serves the sender which comes with the ID.
    pub async fn park(&self, relay: &TestRelay) -> ReachId {
        let parked = relay.client().park().await.expect("park");
        let id = parked.id().clone();
        let feed = self.feed.clone();
        tokio::spawn(async move {
            if let Ok(pipe) = parked.paired().await {
                feed.offer(pipe).expect("the receiver is running");
            }
        });
        id
    }

    pub async fn next(&mut self, what: &str) -> IncomingMessage {
        timeout(STEP, self.inbox.recv())
            .await
            .unwrap_or_else(|_| panic!("{what} did not arrive"))
            .expect("the receiver stopped")
    }
}
