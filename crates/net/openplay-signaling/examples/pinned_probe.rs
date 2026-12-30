//! Connects to an OpenPlay receiver the way a sender does for a discovered one:
//! TLS pinned to `fingerprint`, then sends one `SessionRequest` and prints what
//! comes back. Used to check another implementation of the receiver's server
//! (the Android one, `android/core-net`) against the real Rust client.
//!
//! ```sh
//! cargo run -p openplay-signaling --example pinned_probe -- 127.0.0.1:7290 AB:CD:...
//! ```
//!
//! Prints `CONNECTED`, `SENT <json>` and `RECEIVED <json>` lines, and exits 0 when
//! a reply arrived. A refused connection prints `REFUSED <error>` and exits 2;
//! no reply within 5 seconds prints `NO_REPLY` and exits 3.

use openplay_crypto::client_config_pinned;
use openplay_protocol::{Capabilities, SignalingMessage};
use openplay_signaling::SignalingClient;
use std::process::ExitCode;
use std::time::Duration;
use url::Url;

/// Same as `openplay_common::PROTOCOL_VERSION`, hardcoded as in `tests/loopback.rs`
/// so that this crate does not depend on `openplay-common`.
const PROTOCOL_VERSION: u32 = 3;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [address, fingerprint] = args.as_slice() else {
        eprintln!("usage: pinned_probe <host:port> <sha-256 fingerprint>");
        return ExitCode::from(64);
    };

    let tls = match client_config_pinned(fingerprint) {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("bad fingerprint: {e:#}");
            return ExitCode::from(64);
        }
    };
    let url = match Url::parse(&format!("wss://{address}/")) {
        Ok(url) => url,
        Err(e) => {
            eprintln!("bad address: {e}");
            return ExitCode::from(64);
        }
    };

    let (tx, mut rx) = match SignalingClient::new(url, tls).connect().await {
        Ok(channels) => channels,
        Err(e) => {
            println!("REFUSED {e:#}");
            return ExitCode::from(2);
        }
    };
    println!("CONNECTED");

    let request = SignalingMessage::SessionRequest {
        sender_id: "pinned-probe".to_string(),
        display_name: "Pinned probe".to_string(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities::default(),
        paired: false,
        files_only: false,
    };
    println!(
        "SENT {}",
        serde_json::to_string(&request).expect("a message serialises")
    );
    if tx.send(request).await.is_err() {
        println!("REFUSED the connection closed before the request was sent");
        return ExitCode::from(2);
    }

    match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        Ok(Some(reply)) => {
            println!(
                "RECEIVED {}",
                serde_json::to_string(&reply).expect("a message serialises")
            );
            ExitCode::SUCCESS
        }
        Ok(None) => {
            println!("NO_REPLY the receiver closed the connection");
            ExitCode::from(3)
        }
        Err(_) => {
            println!("NO_REPLY within 5 s");
            ExitCode::from(3)
        }
    }
}
