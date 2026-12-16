//! The receiving side of OpenPlay: network sessions and the screen which shows
//! them. The `openplay-receiver` binary (smart boards) and the PC app use it.

#[cfg(feature = "captions")]
mod captions;
#[cfg(all(test, feature = "captions"))]
mod captions_loopback;
#[cfg(target_os = "linux")]
mod firewall;
mod net;
#[cfg(target_os = "linux")]
mod uxplay;
mod window;

#[cfg(feature = "captions")]
pub use captions::{CaptionProvider, CaptionUnavailable};
pub use net::{start, NetHandle};
pub use window::ReceiverWindow;
