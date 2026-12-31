//! The receiving side of OpenPlay: network sessions and the screen which shows
//! them. The `openplay-receiver` binary (smart boards) and the PC app use it.

mod airplay_rx;
#[cfg(feature = "captions")]
mod captions;
#[cfg(feature = "captions-download")]
mod captions_download;
#[cfg(all(test, feature = "captions"))]
mod captions_loopback;
#[cfg(feature = "captions")]
mod captions_model;
#[cfg(feature = "captions-whisper")]
mod captions_whisper;
#[cfg(target_os = "linux")]
mod firewall;
mod net;
#[cfg(target_os = "linux")]
mod uxplay;
mod window;

#[cfg(feature = "captions")]
pub use captions::{CaptionProvider, CaptionUnavailable};
#[cfg(feature = "captions-download")]
pub use captions_download::PinnedModelInstaller;
#[cfg(feature = "captions")]
pub use captions_model::ModelInstaller;
#[cfg(feature = "captions-whisper")]
pub use captions_whisper::WhisperProvider;
#[cfg(feature = "probe")]
pub use net::probe;
pub use net::{start, NetHandle, ReachSettings, ReachView};
pub use openplay_signaling::ConnectionId;
#[cfg(feature = "probe")]
pub use window::scenes;
pub use window::ReceiverWindow;
