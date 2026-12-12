//! Everything that starts a cast, one file for each way of casting.
//!
//! - `airplay`: send to an AirPlay receiver
//! - `airplay_audio`: send only the computer's sound to an AirPlay receiver (Linux)
//! - `miracast`: send to a Miracast sink (over the network, and Wi-Fi Direct on Linux)
//! - `openplay`: send to an OpenPlay receiver (Allow, a code, then WebRTC)
//! - `capture`: choosing the encoder and turning a capture into a pipeline config
//!
//! What every way of casting shares is here: [`CastSettings`] and the start of a
//! capture.

mod airplay;
mod airplay_audio;
pub(crate) mod capture;
mod miracast;
mod openplay;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use gstreamer_app as gst_app;
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use openplay_airplay::session::{AirPlaySession, SessionEvent as AirPlayEvent};
use openplay_capture::CaptureSession;
use openplay_crypto::pairing::{self, CodeExchange, PairedStore, SessionKey, Side};
use openplay_miracast::session::{MiracastSession, SessionEvent as MiracastEvent};
use openplay_pipeline::{
    probe_best_encoder, system_audio_source, AirPlaySenderPipeline, CaptureConfig, Crop,
    EncoderType, MiracastSenderPipeline, Role, SdpKind, SenderPipeline, StreamCounters,
    WebRtcEvent, WebRtcPeer,
};
use openplay_protocol::{
    Capabilities, RejectReason, Resolution, SessionEndReason, SignalingMessage,
};
use openplay_signaling::SignalingClient;
use url::Url;

use crate::control::{CastControl, CastStats};

use capture::{make_capture_config, select_encoder};

pub use airplay::start_airplay_cast;
pub use airplay_audio::{start_airplay_audio_cast, AirPlayAudioTarget};
pub use miracast::start_miracast_cast;
#[cfg(target_os = "linux")]
pub use miracast::start_miracast_p2p_cast;
pub use openplay::{start_openplay_cast, OpenPlayTarget};

/// Config values needed for an AirPlay cast. The UI fills it from `AppConfig`,
/// so we need not add a new function parameter for every new config field.
#[derive(Debug, Clone)]
pub struct CastSettings {
    pub bitrate_kbps: u32,
    pub framerate: u32,
    pub force_sw_encode: bool,
    /// Name of this sender, shown on the receiver.
    pub display_name: String,
    /// Send the computer's sound also. Only for OpenPlay.
    pub share_audio: bool,
    /// Edges to cut from the picture. Only for OpenPlay.
    pub crop: Crop,
    /// A taller picture is scaled down to this. Only for OpenPlay.
    pub max_height: Option<u32>,
    /// Show a new extra screen on the receiver instead of a copy of this one.
    /// Only for OpenPlay.
    pub second_screen: bool,
}

/// Starts capturing the screen, or a new virtual monitor for a second screen.
async fn start_capture(
    second_screen: bool,
) -> Result<CaptureSession, openplay_capture::CaptureError> {
    if second_screen {
        CaptureSession::start_second_screen().await
    } else {
        CaptureSession::start().await
    }
}
