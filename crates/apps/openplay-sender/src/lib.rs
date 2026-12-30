//! The sharing side of OpenPlay: finding receivers and casting to them. The
//! `openplay-sender` binary and the PC app use it.

mod app;
mod awake;
mod casting;
mod control;
mod dnd;
mod pick_up;
mod receiver_list;
mod remembered;

#[doc(hidden)]
pub use app::MadeUp;
pub use app::SenderApp;
// For the `openplay` command line, which casts without the window.
pub use awake::StayAwake;
pub use casting::{
    start_airplay_cast, start_miracast_cast, start_openplay_cast, CastRoute, CastSettings,
    OpenPlayTarget, ReachTarget,
};
pub use control::{CastControl, FileSend};
pub use receiver_list::{clean_name, DiscoveredReceiver, MiracastMode, MiracastReceiver, Protocol};
