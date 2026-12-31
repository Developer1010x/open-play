//! One side of a Reach session, for checking another implementation of Reach (the
//! Android one, `android/core-reach`) against the real Rust code through the real
//! relay (`tools/openplay-relay`). Loopback only: the relay must be `ws://127.x`.
//!
//! ```sh
//! # A sender: uses the ID, runs unpinned TLS and the signaling client over the
//! # pipe, sends one SessionRequest and prints the reply.
//! cargo run -p openplay-reach --example reach_probe -- sender ws://127.0.0.1:8443 XXXX-XXXX-XXX
//! # A receiver: parks, prints the ID, serves the sender with the real
//! # SignalingServer (fed the pipe), prints the first message, answers Busy.
//! cargo run -p openplay-reach --example reach_probe -- receiver ws://127.0.0.1:8443
//! ```
//!
//! Prints `ID`, `FINGERPRINT`, `CONNECTED`, `SENT <json>` and `RECEIVED <json>`
//! lines and exits 0 when the exchange is done. A failure prints `FAILED <error>`
//! and exits 2; nothing within 15 seconds prints `NO_REPLY` and exits 3. The ID
//! is printed only because this is a test tool: the apps never log it.

use openplay_protocol::{Capabilities, RejectReason, SignalingMessage};
use openplay_reach::{ReachClient, RelayAddress};
use openplay_signaling::{SignalingClient, SignalingServer};
use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// Same as `openplay_common::PROTOCOL_VERSION`, hardcoded as in
/// `openplay-signaling/examples/pinned_probe.rs`.
const PROTOCOL_VERSION: u32 = 3;
const WAIT: Duration = Duration::from_secs(15);

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sender", relay, id] => sender(relay, id).await,
        ["receiver", relay] => receiver(relay).await,
        _ => {
            eprintln!("usage: reach_probe sender <relay> <id> | reach_probe receiver <relay>");
            return ExitCode::from(64);
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::NoReply) => {
            println!("NO_REPLY");
            ExitCode::from(3)
        }
        Err(Failure::Other(e)) => {
            println!("FAILED {e}");
            ExitCode::from(2)
        }
    }
}

enum Failure {
    NoReply,
    Other(String),
}

impl<E: std::fmt::Display> From<E> for Failure {
    fn from(e: E) -> Self {
        Self::Other(e.to_string())
    }
}

fn client(relay: &str) -> Result<ReachClient, Failure> {
    let relay: RelayAddress = relay.parse()?;
    if !relay.to_string().starts_with("ws://127.") {
        return Err(Failure::Other(
            "this probe is for a loopback relay only".into(),
        ));
    }
    Ok(ReachClient::new(relay)?)
}

async fn sender(relay: &str, id: &str) -> Result<(), Failure> {
    let pipe = client(relay)?.connect(&id.parse()?).await?;
    let (tls, seen) = openplay_crypto::client_config_unpinned()?;
    let (tx, mut rx) = SignalingClient::connect_over(pipe, tls).await?;
    let fingerprint = seen.lock().map(|f| f.clone()).unwrap_or(None);
    println!("CONNECTED");
    println!("FINGERPRINT {}", fingerprint.unwrap_or_default());

    let request = SignalingMessage::SessionRequest {
        sender_id: "reach-probe".to_string(),
        display_name: "Reach probe".to_string(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities::default(),
        // Over a relay nothing is remembered.
        paired: false,
        files_only: false,
    };
    println!("SENT {}", serde_json::to_string(&request)?);
    tx.send(request)
        .await
        .map_err(|_| "the connection closed before the request was sent")?;
    match timeout(WAIT, rx.recv()).await {
        Ok(Some(reply)) => {
            println!("RECEIVED {}", serde_json::to_string(&reply)?);
            Ok(())
        }
        _ => Err(Failure::NoReply),
    }
}

async fn receiver(relay: &str) -> Result<(), Failure> {
    let dir = tempfile::tempdir()?;
    let certs = openplay_crypto::CertificateManager::load_or_generate(dir.path())?;
    let mut server = SignalingServer::bind(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        certs.server_config()?,
    )
    .await?;
    let feed = server.stream_feed();
    let (inbox_tx, mut inbox) = mpsc::channel(8);
    tokio::spawn(server.run(inbox_tx));

    let parked = client(relay)?.park().await?;
    println!("FINGERPRINT {}", certs.fingerprint());
    println!("ID {}", parked.id().to_text());
    let pipe = timeout(WAIT, parked.paired())
        .await
        .map_err(|_| Failure::NoReply)??;
    feed.offer(pipe)?;
    println!("CONNECTED");

    let incoming = timeout(WAIT, inbox.recv())
        .await
        .map_err(|_| Failure::NoReply)?
        .ok_or(Failure::NoReply)?;
    println!("RECEIVED {}", serde_json::to_string(&incoming.message)?);
    println!("VIA_FEED {}", incoming.via_feed);
    // Where the real receiver's gate would take over; this probe only says Busy.
    let reply = SignalingMessage::SessionReject {
        reason: RejectReason::Busy,
        wait_secs: None,
    };
    println!("SENT {}", serde_json::to_string(&reply)?);
    incoming.reply.send(reply);
    // Let the reply leave before the pipe is dropped.
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}
