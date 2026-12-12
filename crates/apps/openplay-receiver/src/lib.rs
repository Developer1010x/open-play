//! The receiving side of OpenPlay: network sessions and the screen which shows
//! them. The `openplay-receiver` binary (smart boards) and the PC app use it.

mod net;
mod window;

pub use net::{start, NetHandle};
pub use window::ReceiverWindow;
