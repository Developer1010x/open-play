//! The sharing side of OpenPlay: finding receivers and casting to them. The
//! `openplay-sender` binary and the PC app use it.

mod app;
mod browser;
mod casting;
mod control;
mod receiver_list;

pub use app::SenderApp;
