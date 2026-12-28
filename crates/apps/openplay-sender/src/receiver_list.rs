//! A receiver as the sender knows it, whatever its protocol and however it was
//! found or added, with its key in the list and the cleaning of names that
//! come from the network.
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};

use openplay_discovery::{AirPlayReceiverInfo, ReceiverInfo};

use crate::casting::ReachTarget;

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
    /// OpenPlay receiver on another network, for one cast through a relay. It can only
    /// be made from an ID which the user typed ([`ReachTarget::typed`]), for the same
    /// reason: it is never pinned. It is not kept in the list, since the ID works once.
    ReachOpenPlay {
        target: ReachTarget,
        key: String,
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
    /// The mDNS name, for a receiver found on the network. `MiracastReceiverLost`
    /// carries this name, so the key must be built from it or a lost receiver is
    /// never removed. `None` for one added by hand.
    pub discovered_name: Option<String>,
}

impl DiscoveredReceiver {
    /// Name to show to the user.
    pub fn display_name(&self) -> &str {
        match self {
            DiscoveredReceiver::OpenPlay(r) => &r.display_name,
            DiscoveredReceiver::ManualOpenPlay { display_name, .. } => display_name,
            DiscoveredReceiver::ReachOpenPlay { .. } => "Screen over Reach",
            DiscoveredReceiver::AirPlay(r) => &r.display_name,
            DiscoveredReceiver::Miracast(r) => &r.display_name,
        }
    }

    /// Protocol of this receiver.
    pub fn protocol(&self) -> Protocol {
        match self {
            DiscoveredReceiver::OpenPlay(_)
            | DiscoveredReceiver::ManualOpenPlay { .. }
            | DiscoveredReceiver::ReachOpenPlay { .. } => Protocol::OpenPlay,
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
            | DiscoveredReceiver::ReachOpenPlay { .. }
            | DiscoveredReceiver::AirPlay(_)
            | DiscoveredReceiver::Miracast(_) => None,
        }
    }

    /// Main address to connect to.
    pub fn addr(&self) -> Option<SocketAddr> {
        match self {
            DiscoveredReceiver::ManualOpenPlay { addr, .. } => Some(*addr),
            DiscoveredReceiver::ReachOpenPlay { .. } => None, // only the relay knows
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
            DiscoveredReceiver::ManualOpenPlay { .. }
            | DiscoveredReceiver::ReachOpenPlay { .. }
            | DiscoveredReceiver::Miracast(_) => self.addr().into_iter().collect(),
        }
    }

    /// Wi-Fi Direct device address (for P2P Miracast).
    ///
    /// Linux only. The only caller is in `app/casts.rs`, which starts a Wi-Fi Direct P2P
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

    /// A receiver added by address (typed in, or remembered from an earlier run).
    /// OpenPlay becomes `ManualOpenPlay`, which is never pinned.
    pub fn manual_ip(protocol: Protocol, name: String, ip: IpAddr, port: u16) -> Self {
        match protocol {
            Protocol::OpenPlay => DiscoveredReceiver::ManualOpenPlay {
                display_name: name,
                addr: SocketAddr::new(ip, port),
            },
            Protocol::AirPlay => DiscoveredReceiver::AirPlay(AirPlayReceiverInfo {
                name: format!("manual-airplay-{ip}"),
                display_name: name,
                addresses: vec![ip],
                port,
                device_id: String::new(),
                features: String::new(),
                model: "Manual".to_string(),
            }),
            Protocol::Miracast => DiscoveredReceiver::Miracast(MiracastReceiver {
                display_name: name,
                mode: MiracastMode::Infrastructure { addr: ip, port },
                discovered_name: None,
            }),
        }
    }

    /// A receiver for one cast through a relay. The key says nothing about the ID,
    /// because keys are logged.
    pub fn reach(target: ReachTarget) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = format!("reach-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        DiscoveredReceiver::ReachOpenPlay { target, key }
    }

    /// A Wi-Fi Direct Miracast sink added by its MAC address.
    pub fn manual_p2p(name: String, device_address: String) -> Self {
        DiscoveredReceiver::Miracast(MiracastReceiver {
            display_name: name,
            mode: MiracastMode::WifiDirect { device_address },
            discovered_name: None,
        })
    }

    /// Whether the user added this by address, so it is remembered and can be
    /// removed. Found on the network: never.
    pub fn is_manual(&self) -> bool {
        match self {
            DiscoveredReceiver::ManualOpenPlay { .. } => true,
            // Typed by the user, but there is nothing to remember.
            DiscoveredReceiver::OpenPlay(_) | DiscoveredReceiver::ReachOpenPlay { .. } => false,
            DiscoveredReceiver::AirPlay(r) => r.model == "Manual",
            DiscoveredReceiver::Miracast(r) => r.discovered_name.is_none(),
        }
    }

    /// Unique key, to avoid duplicates in lists.
    pub fn key(&self) -> String {
        match self {
            DiscoveredReceiver::OpenPlay(r) => r.name.clone(),
            DiscoveredReceiver::ManualOpenPlay { addr, .. } => format!("manual-openplay-{addr}"),
            DiscoveredReceiver::ReachOpenPlay { key, .. } => key.clone(),
            DiscoveredReceiver::AirPlay(r) => r.name.clone(),
            DiscoveredReceiver::Miracast(r) => match &r.mode {
                MiracastMode::Infrastructure { addr, .. } => match &r.discovered_name {
                    Some(name) => name.clone(),
                    None => format!("miracast-{addr}"),
                },
                MiracastMode::WifiDirect { device_address } => {
                    format!("miracast-p2p-{device_address}")
                }
            },
        }
    }
}

/// Longest name shown for a receiver.
const MAX_NAME_CHARS: usize = 64;

/// Characters which draw nothing or change how the text around them is drawn:
/// control characters, bidi overrides and isolates, zero-width and format marks,
/// line and paragraph separators. A receiver chooses its own name, so such a
/// name could imitate another or hide its real text.
pub(crate) fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2028}' | '\u{2029}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// An address worth dialling. A receiver which advertises `0.0.0.0` or
/// `127.0.0.1` would make us connect to this very computer.
pub(crate) fn usable_ip(ip: &IpAddr) -> bool {
    !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast())
}

/// A name from the network as one safe line: no hidden characters, not too long.
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !is_hidden_char(*c))
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Unnamed screen".to_string()
    } else {
        cleaned.to_string()
    }
}

impl DiscoveredReceiver {
    /// Cleans what the network told us: the name and the address list. Not for
    /// receivers typed in by the user.
    pub fn cleaned(mut self) -> Self {
        match &mut self {
            DiscoveredReceiver::OpenPlay(r) => {
                r.display_name = clean_name(&r.display_name);
                r.addresses.retain(usable_ip);
            }
            DiscoveredReceiver::AirPlay(r) => {
                r.display_name = clean_name(&r.display_name);
                r.addresses.retain(usable_ip);
            }
            DiscoveredReceiver::Miracast(r) => r.display_name = clean_name(&r.display_name),
            DiscoveredReceiver::ManualOpenPlay { .. }
            | DiscoveredReceiver::ReachOpenPlay { .. } => {}
        }
        self
    }
}

/// Names to show for rows in the list: the second screen with the same name gets
/// " (2)", the third " (3)". Only for display, the keys stay as they are.
pub(crate) fn display_labels(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let nth = names[..=i].iter().filter(|n| *n == name).count();
            if nth == 1 {
                name.to_string()
            } else {
                format!("{name} ({nth})")
            }
        })
        .collect()
}

/// Name for a receiver added by hand without one. Never the address.
pub(crate) fn default_manual_name<'a>(existing: impl Iterator<Item = &'a str>) -> String {
    const BASE: &str = "Screen added by hand";
    let existing: Vec<&str> = existing.collect();
    let mut name = BASE.to_string();
    let mut n = 2;
    while existing.contains(&name.as_str()) {
        name = format!("{BASE} {n}");
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_names_get_numbers_only_in_the_display() {
        assert_eq!(
            display_labels(&["TV", "Board", "TV", "TV"]),
            ["TV", "Board", "TV (2)", "TV (3)"]
        );
    }

    #[test]
    fn hand_added_screens_are_named_without_an_address() {
        assert_eq!(default_manual_name([].into_iter()), "Screen added by hand");
        let taken = ["Screen added by hand", "Screen added by hand 2"];
        assert_eq!(
            default_manual_name(taken.into_iter()),
            "Screen added by hand 3"
        );
    }

    #[test]
    fn network_names_and_addresses_are_cleaned() {
        let info = ReceiverInfo {
            name: "x".into(),
            display_name: "Room\u{202E}1\n\u{200B}".into(),
            addresses: vec![
                "0.0.0.0".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
                "224.0.0.1".parse().unwrap(),
                "192.168.1.5".parse().unwrap(),
            ],
            port: 7290,
            fingerprint: String::new(),
            video_codecs: vec![],
            resolution: String::new(),
            max_fps: 60,
        };
        let DiscoveredReceiver::OpenPlay(r) = DiscoveredReceiver::OpenPlay(info).cleaned() else {
            unreachable!()
        };
        assert_eq!(r.display_name, "Room1");
        assert_eq!(r.addresses, vec!["192.168.1.5".parse::<IpAddr>().unwrap()]);
        assert_eq!(clean_name("\u{200B}"), "Unnamed screen");
        assert_eq!(clean_name(&"n".repeat(100)).chars().count(), 64);
    }
}
