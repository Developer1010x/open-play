//! Try the AirDrop receiver by hand. The terminal stands in for the consent
//! screen: each offer is printed and waits for `y` or `n` and Enter. Every
//! request is printed with its sender's address and the status it got; file
//! bytes never are.
//!
//!     cargo run -p openplay-airdrop --example airdrop_probe -- <interface> <folder> [port]
//!
//! On a Mac the interface is `awdl0`. The port is 8770 unless given; 0 takes
//! any free one. Never tried with an Apple device: see the crate README for
//! the steps and for what such a run must confirm.

use std::io::BufRead;
use std::path::PathBuf;

use openplay_airdrop::{Channels, Config, Event, Question, Receiver, StartError};
use openplay_crypto::CertificateManager;
use tokio::sync::mpsc;

fn usage() -> ! {
    eprintln!("usage: airdrop_probe <interface> <folder> [port]");
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(interface), Some(folder)) = (args.next(), args.next()) else {
        usage();
    };
    let mut config = Config::new(interface, PathBuf::from(folder));
    if let Some(port) = args.next() {
        config.port = port.parse().unwrap_or_else(|_| usage());
    }

    // A new self-signed certificate for each run, kept in memory only.
    let tls = match CertificateManager::generate().and_then(|c| c.server_config()) {
        Ok(tls) => tls,
        Err(e) => {
            eprintln!("could not make a certificate: {e}");
            std::process::exit(1);
        }
    };
    let (receiver, channels) = match Receiver::start(config, tls).await {
        Ok(started) => started,
        Err(e) => {
            eprintln!("could not start: {e}");
            if matches!(e, StartError::NoInterface) {
                let mut names: Vec<String> = if_addrs::get_if_addrs()
                    .map(|all| all.into_iter().map(|i| i.name).collect())
                    .unwrap_or_default();
                names.sort();
                names.dedup();
                eprintln!("interfaces with an address: {}", names.join(" "));
            }
            std::process::exit(1);
        }
    };
    println!("service id {} (_airdrop._tcp)", receiver.service_id());
    for addr in receiver.local_addrs() {
        println!("listening on {addr}");
    }
    for warning in receiver.warnings() {
        println!("WARNING: {warning}");
    }
    println!("Waiting for offers. Ctrl-C stops.");

    // One thread reads the terminal for the whole run. A line answers the
    // question that is up when it arrives; with none up it is thrown away,
    // so nothing typed early can accept a later offer.
    let (lines_tx, mut lines) = mpsc::channel::<String>(8);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines_tx.blocking_send(line).is_err() {
                break;
            }
        }
    });

    let Channels {
        mut events,
        mut requests,
    } = channels;
    let mut open: Option<Question> = None;
    loop {
        tokio::select! {
            Some(note) = requests.recv() => {
                println!("{}  {:?} -> {}", note.address, note.request, note.status);
            }
            event = events.recv() => match event {
                None => break,
                Some(Event::Question(question)) => {
                    println!("\n{}", question.text());
                    println!("Accept? Type y or n and Enter.");
                    open = Some(question);
                }
                Some(Event::Withdrawn { id }) => {
                    if open.as_ref().is_some_and(|q| q.id() == id) {
                        open = None;
                        println!("No answer in time, or the sender left: refused.");
                    }
                }
                Some(Event::Saved { address, files }) => {
                    for file in files {
                        println!("saved from {address}: {} ({} bytes)", file.path.display(), file.bytes);
                    }
                }
                Some(Event::Failed { address, error }) => {
                    println!("transfer from {address} failed, nothing kept: {error}");
                }
            },
            line = lines.recv() => {
                let Some(line) = line else { break };
                let Some(question) = open.take() else { continue };
                // Only an exact yes accepts; anything else refuses.
                if matches!(line.trim(), "y" | "Y" | "yes") {
                    println!("Accepted.");
                    question.accept();
                } else {
                    println!("Refused.");
                    question.refuse();
                }
            }
        }
    }
}
