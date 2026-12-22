//! The Reach relay: a receiver parks here and gets an ID, a sender brings the ID,
//! and the relay then copies bytes between the two. It cannot read those bytes,
//! they are the TLS connection between sender and receiver.
//!
//! No accounts, no database, nothing on disk. Everything is in memory and goes
//! away with the connection. The binary is a thin wrapper, so that tests can run
//! the same [`RelayServer`] in their own process.
//!
//! See `docs/relay-design.md` for the design, the limits and how to run it.
//! EXPERIMENTAL: never tried between two networks.

#![forbid(unsafe_code)]

pub mod cli;
mod config;
pub mod logging;
mod pipe;
mod server;
mod state;

pub use config::RelayConfig;
pub use server::{RelayHandle, RelayServer};
pub use state::Stats;
