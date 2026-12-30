//! A plugin for the Windows app NekoDrop, which runs it as a program of its
//! own: files that NekoDrop is asked to send (for example ones it received
//! from an Apple device) are passed on to an OpenPlay receiver, through the
//! OpenPlay app of the same PC.
//!
//! It is a bridge between two line protocols and nothing else:
//! - towards NekoDrop, JSON lines on stdin and stdout, as NekoDrop's plugin
//!   documentation describes them ([`host`]);
//! - towards OpenPlay, the client of `openplay-local-send`, to 127.0.0.1 only.
//!
//! The token comes from NekoDrop's `config` line (a `secret` setting), never
//! from the command line or a file, and is neither written nor logged. Logs
//! go to stderr and are fixed sentences: no file name, no token, no address.
//! OpenPlay asks its own user before every send, and the receiver asks its
//! user after that; nothing here can answer either.
//!
//! No code of NekoDrop is used. Never run under NekoDrop, and never run on
//! Windows by a person: see the README.

#![forbid(unsafe_code)]

mod bridge;
mod files;
pub mod host;

use std::io::{BufRead, Write};
use std::sync::mpsc;
use std::thread;

use bridge::{Bridge, Event};
use host::{HostLine, Read, MAX_HOST_LINE};

/// Most lines and messages that wait for the bridge. With that many waiting,
/// the threads that read stop reading.
const WAITING_EVENTS: usize = 64;

/// Writes one line to the log NekoDrop keeps for the plugin. Only a sentence
/// written in this crate can get there.
fn log(sentence: &'static str) {
    // If stderr is closed there is nobody to tell.
    let _ = writeln!(std::io::stderr(), "{sentence}");
}

/// Runs the plugin on NekoDrop's two pipes until it says `quit`, closes
/// `input`, or stops reading `output`.
pub fn run<R, W>(input: R, output: W)
where
    R: BufRead + Send + 'static,
    W: Write,
{
    // Bounded: while the bridge is busy, lines wait in NekoDrop's pipe and not
    // in this program's memory.
    let (events, inbox) = mpsc::sync_channel(WAITING_EVENTS);
    let from_host = events.clone();
    let reading = thread::Builder::new().spawn(move || read(input, &from_host));
    if reading.is_err() {
        log("Could not start reading from NekoDrop");
        return;
    }
    Bridge::new(output, events).run(&inbox);
}

/// Hands NekoDrop's lines to the bridge, until `quit` or the end of `input`.
fn read<R: BufRead>(mut input: R, bridge: &mpsc::SyncSender<Event>) {
    let mut line = Vec::new();
    loop {
        match host::read_line(&mut input, MAX_HOST_LINE, &mut line) {
            Ok(Read::Line) => {}
            Ok(Read::TooLong) => {
                log("A line from NekoDrop was too long and was skipped");
                continue;
            }
            Ok(Read::End) | Err(_) => break,
        }
        // The text of a line may hold a path or the token: it is not logged.
        let Some(parsed) = HostLine::parse(&line) else {
            log("A line from NekoDrop was not understood and was skipped");
            continue;
        };
        let quit = matches!(parsed, HostLine::Quit);
        if bridge.send(Event::Host(parsed)).is_err() || quit {
            return;
        }
    }
    let _ = bridge.send(Event::HostGone);
}
