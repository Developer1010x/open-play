//! Reach: a sender and a receiver on different networks meet at a relay.
//!
//! The receiver parks at the relay ([`ReachClient::park`]) and gets a [`ReachId`]
//! to show. The sender gives that ID to the same relay ([`ReachClient::connect`]).
//! Both then hold a [`RelayStream`], the two ends of one pipe. The ordinary
//! OpenPlay signaling connection (TLS, Allow, the code) runs inside that pipe, so
//! the relay carries bytes it cannot read.
//!
//! An ID only lets someone *ask*. It is not a password, and a relay is not
//! trusted: who gets on the screen is still decided by Allow and the code.
//!
//! The relay itself is `tools/openplay-relay`. Both sides share the messages in
//! [`message`]. The design and the threat model are in `docs/relay-design.md`.
//! EXPERIMENTAL: never tried between two networks.

#![forbid(unsafe_code)]

mod client;
mod id;
pub mod message;
mod stream;

pub use client::{Parked, ReachClient, ReachError, RelayAddress};
pub use id::{InvalidReachId, ReachId};
pub use stream::RelayStream;
