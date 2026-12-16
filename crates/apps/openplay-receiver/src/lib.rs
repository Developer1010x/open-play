//! The receiving side of OpenPlay: network sessions and the screen which shows
//! them. The `openplay-receiver` binary (smart boards) and the PC app use it.

#[cfg(target_os = "linux")]
mod firewall;
mod net;
#[cfg(target_os = "linux")]
mod uxplay;
mod window;

pub use net::{start, NetHandle};
pub use window::ReceiverWindow;
