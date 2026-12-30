//! AirPlay sender protocol.
//!
//! This crate has the HTTP/plist session layer, feature negotiation, TLV8, NTP
//! timing, the mirror stream, HAP pairing (SRP-6a over the RFC 5054 3072-bit group
//! with SHA-512, then Ed25519/X25519 and ChaCha20-Poly1305), and FairPlay.
//!
//! # Interoperability status
//!
//! If a receiver is rejecting the connection, read `docs/crypto.md` before you
//! start debugging.
//!
//! - **HAP pairing** was using a fabricated SRP group, so it could never succeed.
//!   This is fixed now (see [`srp`]). Transient pairing was reported working
//!   against a Mac in issue #27 (not independently reproduced; no log in the
//!   repo). Video after pairing is issue #66.
//! - **FairPlay** is not used: [`fairplay`] has no callers. A receiver that
//!   does not advertise transient pairing (such as Apple TV 2nd/3rd
//!   generation) is refused by OpenPlay before pairing is tried.
//! - **Audio** ([`raop`], classic AirPlay audio over RTSP) sends this computer's
//!   sound unencrypted or with the RSA key wrap. It is **not tested against real
//!   AirPlay hardware**, and it refuses receivers that want FairPlay, MFi
//!   authentication, a password or pairing for audio.

pub mod control_channel;
pub mod fairplay;
pub mod features;
pub mod hap_pairing;
pub mod http_session;
pub mod mirror_header;
pub mod mirror_stream;
pub mod ntp;
mod plist_guard;
pub mod raop;
pub mod session;
pub mod srp;
pub mod tlv8;

use thiserror::Error;

/// Errors from the AirPlay sender.
#[derive(Error, Debug)]
pub enum AirPlayError {
    #[error("Connection failed: {0}")]
    Connection(String),

    #[error("HTTP error: {0}")]
    Http(String),

    #[error("NTP server error: {0}")]
    Ntp(String),

    #[error("Mirror stream error: {0}")]
    MirrorStream(String),

    #[error("Receiver does not support mirroring")]
    MirroringNotSupported,

    #[error("Negotiation failed: {0}")]
    Negotiation(String),

    /// The receiver replied to a request with a status line which is not a
    /// success.
    ///
    /// We keep the code as a number so that callers can check it directly.
    /// The fallback to HAP pairing in `session.rs` matches on `code`. Earlier
    /// it was parsing the code back out of the *text* of a `Negotiation`
    /// error, so two functions depended on the message format and nothing was
    /// enforcing it. The message still reads the same:
    /// `POST /stream failed: HTTP/1.1 404 Not Found`.
    #[error("{request} failed: {status_line}")]
    HttpStatus {
        /// The request we sent, e.g. `POST /stream`.
        request: &'static str,
        /// Status code taken from the first line of the response.
        code: u16,
        /// That first line as it is, for the person reading the error.
        status_line: String,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Plist error: {0}")]
    Plist(String),

    #[error("FairPlay error: {0}")]
    FairPlay(String),

    #[error("Pairing error: {0}")]
    Pairing(String),

    /// AirPlay audio (RAOP) failed or was refused. The text is meant for the
    /// person: it says what the receiver wanted that OpenPlay cannot do.
    #[error("AirPlay audio: {0}")]
    Raop(String),

    #[error("Session closed")]
    SessionClosed,
}
