//! Quick Send for helper programs on the same computer.
//!
//! A program on this computer may ask the OpenPlay app to Quick Send files to
//! an OpenPlay receiver. This crate is the whole of it but the window: the
//! messages, the handshake, the listener ([`Endpoint`]), the folder the bytes
//! wait in ([`SpooledFiles`]), and the [`client`] a helper program uses.
//!
//! Any program on the computer can reach the port, so:
//! - it listens on 127.0.0.1 only, and a caller must first prove that it has
//!   the [`Token`]. The token itself is never sent. A caller that does not
//!   speak the protocol gets no byte back;
//! - the client sends bytes, never a path. Nothing it names is opened;
//! - each send is a [`Question`] for a person. Nothing here answers one, and
//!   no timer does.
//!
//! What it cannot stop is a program that runs as the same user, or an
//! administrator: those can read the token. See `docs/local-send.md`.
//!
//! No token, proof or file name is logged.

pub mod client;
mod connection;
mod handshake;
mod line;
mod message;
mod rate;
mod server;
mod spool;
mod state;
mod token;

#[cfg(test)]
mod tests;

pub use message::{
    ClientMessage, FileItem, Reason, SendState, ServerMessage, MAX_CONTROL_LINE, MAX_DATA_BYTES,
};
pub use openplay_common::DEFAULT_LOCAL_SEND_PORT;
pub use server::Endpoint;
pub use spool::{sweep, SpooledFiles};
pub use state::{Arrived, Incoming, Peer, Question, Report, Ticket, ANSWER_AFTER};
pub use token::{Token, TokenError};
