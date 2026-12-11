use std::net::{IpAddr, SocketAddr};

use openplay_discovery::{AirPlayReceiverInfo, ReceiverInfo};

/// Protocol of a discovered receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    OpenPlay,
    AirPlay,
    Miracast,
}

impl Protocol {
    /// Short name for the UI.
    pub fn label(&self) -> &'static str {
        match self {
            Protocol::OpenPlay => "OpenPlay",
            Protocol::AirPlay => "AirPlay",
            Protocol::Miracast => "Miracast",
        }
    }
}

/// A discovered receiver of any protocol, with a common interface.
#[derive(Debug, Clone)]
pub enum DiscoveredReceiver {
    OpenPlay(ReceiverInfo),
    /// OpenPlay receiver added by address. It is a separate variant so that nothing
    /// coming from the network can pretend to be one and turn off certificate
    /// pinning.
    ManualOpenPlay {
        display_name: String,
        addr: SocketAddr,
    },
    AirPlay(AirPlayReceiverInfo),
    Miracast(MiracastReceiver),
}

/// Miracast connection mode.
#[derive(Debug, Clone)]
pub enum MiracastMode {
    /// MICE: Miracast over Infrastructure (the existing Wi-Fi network).
    Infrastructure { addr: IpAddr, port: u16 },
    /// Wi-Fi Direct P2P, connected through wpa_supplicant P2P.
    WifiDirect { device_address: String },
}

/// A Miracast receiver (added by hand or found through Wi-Fi Direct).
#[derive(Debug, Clone)]
pub struct MiracastReceiver {
    pub display_name: String,
    pub mode: MiracastMode,
}

impl DiscoveredReceiver {
    /// Name to show to the user.
    pub fn display_name(&self) -> &str {
        match self {
            DiscoveredReceiver::OpenPlay(r) => &r.display_name,
            DiscoveredReceiver::ManualOpenPlay { display_name, .. } => display_name,
            DiscoveredReceiver::AirPlay(r) => &r.display_name,
            DiscoveredReceiver::Miracast(r) => &r.display_name,
        }
    }

    /// Protocol of this receiver.
    pub fn protocol(&self) -> Protocol {
        match self {
            DiscoveredReceiver::OpenPlay(_) | DiscoveredReceiver::ManualOpenPlay { .. } => {
                Protocol::OpenPlay
            }
            DiscoveredReceiver::AirPlay(_) => Protocol::AirPlay,
            DiscoveredReceiver::Miracast(_) => Protocol::Miracast,
        }
    }

    /// TLS certificate fingerprint of the receiver, from its mDNS `fp` TXT key.
    ///
    /// Only OpenPlay receivers publish it. A discovered receiver cannot be connected
    /// without it: its certificate is self-signed, so only the fingerprint separates
    /// it from any other host which answers.
    pub fn fingerprint(&self) -> Option<&str> {
        match self {
            DiscoveredReceiver::OpenPlay(r) => Some(&r.fingerprint),
            DiscoveredReceiver::ManualOpenPlay { .. }
            | DiscoveredReceiver::AirPlay(_)
            | DiscoveredReceiver::Miracast(_) => None,
        }
    }

    /// Main address to connect to.
    pub fn addr(&self) -> Option<SocketAddr> {
        match self {
            DiscoveredReceiver::ManualOpenPlay { addr, .. } => Some(*addr),
            DiscoveredReceiver::OpenPlay(r) => {
                r.addresses.first().map(|ip| SocketAddr::new(*ip, r.port))
            }
            DiscoveredReceiver::AirPlay(r) => {
                r.addresses.first().map(|ip| SocketAddr::new(*ip, r.port))
            }
            DiscoveredReceiver::Miracast(r) => match &r.mode {
                MiracastMode::Infrastructure { addr, port } => Some(SocketAddr::new(*addr, *port)),
                MiracastMode::WifiDirect { .. } => None, // No IP until P2P group formed
            },
        }
    }

    /// All addresses advertised by the receiver, most connectable first.
    ///
    /// `addr()` gives only the first one, which is not enough for OpenPlay. A
    /// receiver on a Docker machine advertises bridge addresses along with the real
    /// one, and `172.17.0.1` comes before `192.168.1.10` because
    /// `sort_by_connectability` ranks all routable IPv4 equally and then breaks the
    /// tie on numeric value. Dialling only the first address reaches the *sender's
    /// own* Docker bridge and never the receiver.
    ///
    /// Ranking alone cannot fix this. The sender's `docker0` really is
    /// `172.17.0.1/16`, so a same-subnet test also picks the wrong address. So the
    /// caller tries them in order, and the pinned certificate tells which one was
    /// the real receiver.
    pub fn addrs(&self) -> Vec<SocketAddr> {
        match self {
            DiscoveredReceiver::OpenPlay(r) => r
                .addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, r.port))
                .collect(),
            DiscoveredReceiver::AirPlay(r) => r
                .addresses
                .iter()
                .map(|ip| SocketAddr::new(*ip, r.port))
                .collect(),
            DiscoveredReceiver::ManualOpenPlay { .. } | DiscoveredReceiver::Miracast(_) => {
                self.addr().into_iter().collect()
            }
        }
    }

    /// Wi-Fi Direct device address (for P2P Miracast).
    ///
    /// Linux only. The only caller is in `app.rs`, which starts a Wi-Fi Direct P2P
    /// cast, and that is Linux only because `wifi_direct.rs` controls wpa_supplicant
    /// over D-Bus. Without this gate the method is dead code on macOS and Windows,
    /// and `clippy -D warnings` fails there.
    #[cfg(target_os = "linux")]
    pub fn wifi_direct_address(&self) -> Option<&str> {
        match self {
            DiscoveredReceiver::Miracast(r) => match &r.mode {
                MiracastMode::WifiDirect { device_address } => Some(device_address),
                _ => None,
            },
            _ => None,
        }
    }

    /// Tells if this is a Wi-Fi Direct Miracast receiver.
    pub fn is_wifi_direct(&self) -> bool {
        matches!(self, DiscoveredReceiver::Miracast(r) if matches!(&r.mode, MiracastMode::WifiDirect { .. }))
    }

    /// Unique key, to avoid duplicates in lists.
    pub fn key(&self) -> String {
        match self {
            DiscoveredReceiver::OpenPlay(r) => r.name.clone(),
            DiscoveredReceiver::ManualOpenPlay { addr, .. } => format!("manual-openplay-{addr}"),
            DiscoveredReceiver::AirPlay(r) => r.name.clone(),
            DiscoveredReceiver::Miracast(r) => match &r.mode {
                MiracastMode::Infrastructure { addr, .. } => format!("miracast-{addr}"),
                MiracastMode::WifiDirect { device_address } => {
                    format!("miracast-p2p-{device_address}")
                }
            },
        }
    }
}
