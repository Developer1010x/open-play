//! Miracast / Wi-Fi Display sender protocol.
//!
//! There are two transports:
//!
//! - **MICE** (Miracast over Infrastructure): both devices are already on the same
//!   network. Works on all platforms.
//! - **Wi-Fi Direct P2P**: Linux only, we talk to wpa_supplicant over D-Bus. See
//!   `wifi_direct`. The related code in [`session`] is also gated for Linux.
//!
//! In both cases WFD negotiation is RTSP M1 to M7 ([`rtsp_server`]), video
//! parameters come from [`wfd_params`], and then H.264 is sent as MPEG2-TS over
//! RTP/UDP.
//!
//! Please note the roles. In WFD the **source is the RTSP server**. Over Wi-Fi
//! Direct we listen for the sink to connect to us (and connect to it ourselves if
//! it does not). Over MICE we open the TCP connection to the sink.

pub mod rtsp_server;
pub mod session;
pub mod wfd_params;

/// Wi-Fi Direct P2P discovery through wpa_supplicant D-Bus.
/// Available only on Linux, where wpa_supplicant is there.
#[cfg(target_os = "linux")]
pub mod wifi_direct;

use thiserror::Error;

/// Errors from the Miracast sender.
#[derive(Error, Debug)]
pub enum MiracastError {
    #[error("RTSP error: {0}")]
    Rtsp(String),

    /// The sink stopped responding. This is kept separate from
    /// [`MiracastError::Rtsp`] because a stalled sink gives no error message at all.
    /// The read just never returns, so we have to end the cast using our own timer.
    #[error("RTSP timed out after {0:?} waiting for the sink")]
    RtspTimeout(std::time::Duration),

    #[error("WFD negotiation failed: {0}")]
    Negotiation(String),

    #[error("Connection failed: {0}")]
    Connection(String),

    #[error("No compatible video format")]
    NoCompatibleFormat,

    #[error("Pipeline error: {0}")]
    Pipeline(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Session closed")]
    SessionClosed,
}
