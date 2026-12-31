//! A sender's whole approval handshake against an OpenPlay receiver: TLS pinned
//! to `fingerprint`, `SessionRequest`, the wait for Allow, then the typed code or
//! the remembered secret, and `SessionAccept` believed only after the receiver
//! has proved itself. Used to check another implementation of the receiver (the
//! Android one: `android/core-crypto`'s RustSenderInteropTest, run by
//! `scripts/android-pairing-interop`) against Rust's pairing.
//!
//! **This is a mirror of the sender's handshake, not the sender's code.**
//! `wait_for_session_accept` in
//! `crates/apps/openplay-sender/src/casting/openplay/handshake.rs` is private
//! to that crate, and the crate needs GStreamer and egui to build. This probe
//! makes the same `openplay_crypto::pairing` calls in the same order, with the
//! same rule (an accept before the receiver's proof is refused), and keeps
//! remembered receivers in a `PairedStore` keyed by the fingerprint, as the
//! sender's `paired-receivers.json`. What differs: the code is read from stdin,
//! not from the window; there is no status line, no Stop and no reconnect. If
//! `handshake.rs` changes how it proves itself, change this too.
//!
//! ```sh
//! cargo run -p openplay-signaling --example pairing_probe -- \
//!     127.0.0.1:7290 AB:CD:... /tmp/paired-receivers.json \
//!     [--twice] [--record <file>] [--replay <file>] [--hold <seconds>]
//! ```
//!
//! `--hold <seconds>` keeps the connection open that long after `ACCEPTED`,
//! so a test can see the receiver's connected page before the probe leaves.
//!
//! Prints one line per step: `CONNECTED`, `CODE_WANTED` (then reads the code
//! from stdin; with `--twice` it reads a second code and sends both answers back
//! to back, as a sender trying a second guess on one Allow would),
//! `CODE_SENT`, `RECEIVER_PROVED_CODE`, `AUTH_SENT`, `RECEIVER_PROVED_SECRET`,
//! `ACCEPTED`. The code is never printed. Exit 0 on an accept after a proof;
//! 2 if the connection is refused; 3 if the receiver closes or says nothing for
//! 120 s; 4 if the receiver fails its proof or accepts without one (`UNPROVEN
//! <what>`); 5 on a `session_reject` (`REJECTED <json>`).
//!
//! Two test-only modes check that an answer cannot be used twice (#187):
//! `--record <file>` appends each `pairing_response` or `auth_response` this
//! probe sends to `file`, one JSON line each; `--replay <file>` sends those
//! recorded answers back instead of working any out, as an eavesdropper who
//! saw an earlier exchange would. A replaying probe never reads the remembered
//! secret (it says `paired` only if the recording holds an `auth_response`),
//! prints `REPLAY_SENT`, `REPLAY_CONFIRMED` if the receiver took it, and exits
//! 6 with `REPLAY_ACCEPTED` if the receiver let it in. The recorded lines hold
//! a SPAKE2 message and a proof, never the code or the secret; keep the file
//! in a directory the test owns.

use openplay_crypto::client_config_pinned;
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, Side};
use openplay_protocol::{Capabilities, RejectReason, SignalingMessage};
use openplay_signaling::SignalingClient;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

/// Same as `openplay_common::PROTOCOL_VERSION`, hardcoded as in `pinned_probe.rs`.
const PROTOCOL_VERSION: u32 = 3;

/// Stands in for the sender's install id (`sender-id` in its data directory),
/// so the receiver sees one `sender_id` across runs and can remember it.
const INSTALL_ID: &str = "pairing-probe-install";

/// Long enough for a person; a test that stalls still ends.
const SILENCE_LIMIT: Duration = Duration::from_secs(120);

enum Proof {
    NotAsked,
    CodeSent {
        key: pairing::SessionKey,
    },
    SecretSent {
        receiver_nonce: String,
        nonce: String,
    },
    Verified,
    /// A recorded answer was sent: nothing this probe could check.
    Replayed,
}

/// The probe's options after the three positional arguments.
#[derive(Default)]
struct Options {
    twice: bool,
    record: Option<PathBuf>,
    replay: Option<PathBuf>,
    hold: Option<Duration>,
}

fn parse_options(rest: &[String]) -> Option<Options> {
    let mut options = Options::default();
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--twice" => options.twice = true,
            "--record" => options.record = Some(PathBuf::from(rest.next()?)),
            "--replay" => options.replay = Some(PathBuf::from(rest.next()?)),
            "--hold" => options.hold = Some(Duration::from_secs(rest.next()?.parse().ok()?)),
            _ => return None,
        }
    }
    Some(options)
}

/// Appends one answer to the `--record` file.
fn record(path: &Option<PathBuf>, message: &SignalingMessage) {
    let Some(path) = path else { return };
    let line = serde_json::to_string(message).expect("a message serialises");
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| writeln!(file, "{line}"));
    if let Err(e) = written {
        println!("RECORD_FAILED {e}");
    }
}

/// The answers in a `--replay` file: the first `pairing_response` and the first
/// `auth_response`, either of which may be missing.
fn load_replay(path: &PathBuf) -> Option<(Option<SignalingMessage>, Option<SignalingMessage>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut code = None;
    let mut auth = None;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<SignalingMessage>(line).ok()? {
            m @ SignalingMessage::PairingResponse { .. } => {
                code.get_or_insert(m);
            }
            m @ SignalingMessage::AuthResponse { .. } => {
                auth.get_or_insert(m);
            }
            _ => return None,
        }
    }
    Some((code, auth))
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: pairing_probe <host:port> <fingerprint> <paired-receivers.json> \
                 [--twice] [--record <file>] [--replay <file>] [--hold <seconds>]";
    let (address, fingerprint, store_path, options) = match args.as_slice() {
        [a, f, s, rest @ ..] => match parse_options(rest) {
            Some(options) => (a, f, s, options),
            None => {
                eprintln!("{usage}");
                return ExitCode::from(64);
            }
        },
        _ => {
            eprintln!("{usage}");
            return ExitCode::from(64);
        }
    };
    let twice = options.twice;
    let replay = match &options.replay {
        Some(path) => match load_replay(path) {
            Some(answers) => Some(answers),
            None => {
                eprintln!("cannot read the replay file");
                return ExitCode::from(64);
            }
        },
        None => None,
    };
    let tls = match client_config_pinned(fingerprint) {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("bad fingerprint: {e:#}");
            return ExitCode::from(64);
        }
    };
    let Ok(url) = Url::parse(&format!("wss://{address}/")) else {
        eprintln!("bad address");
        return ExitCode::from(64);
    };
    let store = PairedStore::new(PathBuf::from(store_path));
    // A replaying probe stands in for someone without the secret.
    let secret = if replay.is_some() {
        None
    } else {
        store.secret(fingerprint)
    };
    let paired = match &replay {
        Some((_, auth)) => auth.is_some(),
        None => secret.is_some(),
    };

    // Typed codes, one per line, as the sender's window hands them over.
    let (code_tx, mut codes) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if code_tx.send(line.trim().to_string()).is_err() {
                return;
            }
        }
    });

    let (outgoing, mut incoming) = match SignalingClient::new(url, tls).connect().await {
        Ok(channels) => channels,
        Err(e) => {
            println!("REFUSED {e:#}");
            return ExitCode::from(2);
        }
    };
    println!("CONNECTED");

    let request = SignalingMessage::SessionRequest {
        sender_id: pairing::sender_id_for(INSTALL_ID, fingerprint),
        display_name: "Pairing probe".to_string(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: Capabilities {
            video_codecs: vec!["h264".to_string()],
            audio_codecs: Vec::new(),
            max_resolution: None,
            max_framerate: Some(30),
            supports_cursor: true,
        },
        paired,
        files_only: false,
    };
    if outgoing.send(request).await.is_err() {
        println!("CLOSED before the request was sent");
        return ExitCode::from(3);
    }

    let mut proof = Proof::NotAsked;
    loop {
        let message = match tokio::time::timeout(SILENCE_LIMIT, incoming.recv()).await {
            Ok(Some(message)) => message,
            Ok(None) => {
                println!("CLOSED");
                return ExitCode::from(3);
            }
            Err(_) => {
                println!("NO_REPLY");
                return ExitCode::from(3);
            }
        };
        match message {
            SignalingMessage::PairingChallenge { .. } | SignalingMessage::AuthChallenge { .. }
                if replay.is_some() =>
            {
                let (code, auth) = replay.as_ref().expect("checked above");
                let recorded = match message {
                    SignalingMessage::PairingChallenge { .. } => code,
                    _ => auth,
                };
                let Some(recorded) = recorded else {
                    println!("NOTHING_TO_REPLAY");
                    return ExitCode::from(64);
                };
                if outgoing.send(recorded.clone()).await.is_err() {
                    println!("CLOSED");
                    return ExitCode::from(3);
                }
                println!("REPLAY_SENT");
                proof = Proof::Replayed;
            }
            SignalingMessage::PairingConfirm { .. } | SignalingMessage::AuthConfirm { .. }
                if matches!(proof, Proof::Replayed) =>
            {
                println!("REPLAY_CONFIRMED");
            }
            SignalingMessage::SessionAccept { .. } if matches!(proof, Proof::Replayed) => {
                println!("REPLAY_ACCEPTED");
                return ExitCode::from(6);
            }
            SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                println!("CODE_WANTED");
                let guesses = if twice { 2 } else { 1 };
                let mut first_key = None;
                for _ in 0..guesses {
                    let Some(code) = codes.recv().await else {
                        println!("CLOSED no code was typed");
                        return ExitCode::from(3);
                    };
                    let (exchange, message) = CodeExchange::start(Side::Sender, &code, fingerprint);
                    let key = match exchange.finish(&receiver_pub_ecdh) {
                        Ok(key) => key,
                        Err(e) => {
                            println!("UNPROVEN the receiver's challenge is broken: {e}");
                            return ExitCode::from(4);
                        }
                    };
                    let answer = SignalingMessage::PairingResponse {
                        sender_pub_ecdh: message,
                        pin_proof: key.proof(Side::Sender),
                    };
                    record(&options.record, &answer);
                    if outgoing.send(answer).await.is_err() {
                        println!("CLOSED");
                        return ExitCode::from(3);
                    }
                    println!("CODE_SENT");
                    first_key.get_or_insert(key);
                }
                // With `--twice` the receiver may only ever confirm the first.
                proof = Proof::CodeSent {
                    key: first_key.expect("at least one guess"),
                };
            }
            SignalingMessage::PairingConfirm { confirm, .. } => {
                let Proof::CodeSent { key } = &proof else {
                    println!("UNPROVEN a confirm for a code never sent");
                    return ExitCode::from(4);
                };
                if !key.verify(Side::Receiver, &confirm) {
                    println!("UNPROVEN the receiver could not prove it knows the code");
                    return ExitCode::from(4);
                }
                if let Err(e) = store.remember(fingerprint, &key.remembered_secret()) {
                    println!("STORE_FAILED {e}");
                }
                println!("RECEIVER_PROVED_CODE");
                proof = Proof::Verified;
            }
            SignalingMessage::AuthChallenge { nonce } => {
                let Some(secret) = &secret else {
                    println!("UNPROVEN the receiver expects a pairing this sender does not have");
                    return ExitCode::from(4);
                };
                let mine = pairing::random_hex();
                let answer = SignalingMessage::AuthResponse {
                    proof: pairing::auth_proof(secret, Side::Sender, &nonce, &mine, fingerprint),
                    nonce: mine.clone(),
                };
                record(&options.record, &answer);
                if outgoing.send(answer).await.is_err() {
                    println!("CLOSED");
                    return ExitCode::from(3);
                }
                println!("AUTH_SENT");
                proof = Proof::SecretSent {
                    receiver_nonce: nonce,
                    nonce: mine,
                };
            }
            SignalingMessage::AuthConfirm { proof: theirs } => {
                let (
                    Proof::SecretSent {
                        receiver_nonce,
                        nonce,
                    },
                    Some(secret),
                ) = (&proof, &secret)
                else {
                    println!("UNPROVEN a confirm for a pairing never offered");
                    return ExitCode::from(4);
                };
                if !pairing::verify_auth_proof(
                    secret,
                    Side::Receiver,
                    receiver_nonce,
                    nonce,
                    fingerprint,
                    &theirs,
                ) {
                    println!("UNPROVEN this is not the receiver paired with earlier");
                    return ExitCode::from(4);
                }
                println!("RECEIVER_PROVED_SECRET");
                proof = Proof::Verified;
            }
            SignalingMessage::SessionAccept { .. } => {
                if !matches!(proof, Proof::Verified) {
                    println!("UNPROVEN the receiver accepted without a proof");
                    return ExitCode::from(4);
                }
                println!("ACCEPTED");
                if let Some(hold) = options.hold {
                    let _ = std::io::stdout().flush();
                    tokio::time::sleep(hold).await;
                }
                return ExitCode::SUCCESS;
            }
            SignalingMessage::SessionReject { reason, wait_secs } => {
                // A replaying probe shares the store path but is not its owner.
                if reason == RejectReason::NotPaired && replay.is_none() {
                    let _ = store.forget(fingerprint);
                }
                println!(
                    "REJECTED {}",
                    serde_json::to_string(&SignalingMessage::SessionReject { reason, wait_secs })
                        .expect("a message serialises")
                );
                return ExitCode::from(5);
            }
            _ => {}
        }
    }
}
