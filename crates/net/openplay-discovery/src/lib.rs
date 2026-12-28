//! mDNS service advertisement and browsing.
//!
//! Advertises OpenPlay receivers, and browses for all three receiver types that
//! we support:
//!
//! - `_openplay._tcp.local.`: other OpenPlay instances
//! - `_airplay._tcp.local.`: AirPlay receivers
//! - `_raop._tcp.local.`: an AirPlay receiver's audio service, looked up once
//!   per audio cast by [`find_raop_service`]
//! - `_display._tcp.local.`, `_miracast._tcp.local.`, `_wfd._tcp.local.`:
//!   Miracast sinks, because different sinks advertise different types
//!
//! On Linux, Miracast peers can also be found over Wi-Fi Direct. That code is in
//! `openplay-miracast`, not here.

pub mod address;
mod advertiser;
pub mod airplay_browser;
pub mod airplay_record;
mod browser;
pub mod miracast_browser;
pub mod raop_lookup;
mod record;

pub use address::sort_by_connectability;
pub use advertiser::ReceiverAdvertiser;
pub use airplay_browser::{AirPlayBrowser, AirPlayReceiverInfo};
pub use airplay_record::AirPlayTxtRecord;
pub use browser::{ReceiverBrowser, ReceiverInfo};
pub use miracast_browser::{MiracastBrowser, MiracastReceiverInfo};
pub use raop_lookup::{find_raop_service, RaopServiceInfo, RAOP_SERVICE_TYPE};
pub use record::TxtRecord;

use thiserror::Error;

/// mDNS service type for OpenPlay receivers.
pub const SERVICE_TYPE: &str = "_openplay._tcp.local.";

/// mDNS service type for AirPlay receivers.
pub const AIRPLAY_SERVICE_TYPE: &str = "_airplay._tcp.local.";

/// Default signaling port.
pub const DEFAULT_PORT: u16 = 7290;

/// What can fail in the mDNS daemon or when a service is registered.
#[derive(Error, Debug)]
pub enum DiscoveryError {
    #[error("mDNS error: {0}")]
    Mdns(String),

    #[error("Service registration failed: {0}")]
    Registration(String),
}

/// Events emitted during receiver discovery.
#[derive(Debug, Clone)]
pub enum DiscoveryEvent {
    /// An OpenPlay receiver was found on the network.
    ReceiverFound(ReceiverInfo),
    /// An OpenPlay receiver is no longer available.
    ReceiverLost { name: String },
    /// An AirPlay receiver was found on the network.
    AirPlayReceiverFound(AirPlayReceiverInfo),
    /// An AirPlay receiver is no longer available.
    AirPlayReceiverLost { name: String },
    /// A Miracast MICE receiver was found on the network.
    MiracastReceiverFound(MiracastReceiverInfo),
    /// A Miracast MICE receiver is no longer available.
    MiracastReceiverLost { name: String },
}
