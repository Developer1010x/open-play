//! OpenPlay's own AirPlay receiver: iPhones, iPads and Macs mirror to OpenPlay.
//!
//! A Rust port of UxPlay 1.73.7 (GPL-3.0; `third_party/uxplay/`, credits in
//! `third_party/README.md` and this crate's README), FairPlay included, by the
//! maintainer decision of 22 December 2026 in `docs/crypto.md`. The plan, the
//! module map from the C files and what has been verified are in
//! `docs/airplay-rust-receiver.md`.
//!
//! One real Apple device has mirrored through it, on Android (25 December 2026,
//! `docs/evidence/android-airplay/`), never on the desktop receiver. Otherwise
//! it is checked against UxPlay's own C (differential tests) and in loopback.
//!
//! This crate draws nothing and asks nobody: whether a device may pair is the
//! caller's decision (the receiver's Allow screen and code).

pub mod advertise;
pub mod bplist;
pub mod conn;
#[cfg(test)]
mod conn_tests;
pub mod fairplay;
pub mod gate;
pub mod mirror;
pub mod pairing;
pub mod playout;
pub mod rtsp;
pub mod server;
#[cfg(test)]
mod server_tests;
#[cfg(any(test, feature = "test-client"))]
pub mod test_client;
pub mod txt;
