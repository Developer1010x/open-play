//! A one-off lookup of an AirPlay receiver's audio service, `_raop._tcp`.
//!
//! An AirPlay device publishes two services ("Unofficial AirPlay Protocol
//! Specification" 2.1, <https://nto.github.io/AirPlay.html>): `_airplay._tcp`
//! for video and `_raop._tcp` for audio. The audio one has its own port (on an
//! old Apple TV it is not the AirPlay port: 49152 against 7000 in that
//! document's example) and the TXT keys that say how audio must be sent (`et`,
//! `pw`, `sf`, `tp`). Its instance name is `<MAC without colons>@<name>`,
//! e.g. `5855CA1AE288@Apple TV`, and the MAC is the `deviceid` of the
//! `_airplay._tcp` record, which is how the two are matched here.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent};
use tracing::{debug, warn};

use crate::DiscoveryError;

/// mDNS service type of AirPlay audio (RAOP).
pub const RAOP_SERVICE_TYPE: &str = "_raop._tcp.local.";

/// What the `_raop._tcp` record of one receiver says.
#[derive(Debug, Clone)]
pub struct RaopServiceInfo {
    pub fullname: String,
    pub addresses: Vec<IpAddr>,
    /// The RTSP port for audio.
    pub port: u16,
    /// Every TXT key and value.
    pub txt: Vec<(String, String)>,
}

/// True if a `_raop._tcp` instance name belongs to the device with this
/// AirPlay `deviceid` (`58:55:CA:1A:E2:88` matches `5855CA1AE288@...`).
pub fn raop_name_matches(fullname: &str, device_id: &str) -> bool {
    let wanted: String = device_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    if wanted.is_empty() {
        return false;
    }
    fullname
        .split_once('@')
        .is_some_and(|(mac, _)| mac.eq_ignore_ascii_case(&wanted))
}

/// Browses `_raop._tcp` for up to `wait` and returns the record of the device
/// with this AirPlay `deviceid`, or `None` if it did not answer in time.
///
/// Blocking: call it from a blocking thread.
pub fn find_raop_service(
    device_id: &str,
    wait: Duration,
) -> Result<Option<RaopServiceInfo>, DiscoveryError> {
    let daemon = ServiceDaemon::new()
        .map_err(|e| DiscoveryError::Mdns(format!("Failed to create mDNS daemon for RAOP: {e}")))?;
    let events = daemon
        .browse(RAOP_SERVICE_TYPE)
        .map_err(|e| DiscoveryError::Mdns(format!("Failed to browse RAOP services: {e}")))?;

    let deadline = Instant::now() + wait;
    let mut found = None;
    while let Ok(event) = events.recv_deadline(deadline) {
        let ServiceEvent::ServiceResolved(info) = event else {
            continue;
        };
        debug!(name = info.get_fullname(), "RAOP service seen");
        if !raop_name_matches(info.get_fullname(), device_id) {
            continue;
        }
        let mut addresses: Vec<IpAddr> = info.get_addresses().iter().copied().collect();
        crate::address::sort_by_connectability(&mut addresses);
        found = Some(RaopServiceInfo {
            fullname: info.get_fullname().to_string(),
            addresses,
            port: info.get_port(),
            txt: info
                .get_properties()
                .iter()
                .map(|p| (p.key().to_string(), p.val_str().to_string()))
                .collect(),
        });
        break;
    }

    if let Err(e) = daemon.shutdown() {
        warn!("Failed to shut down the RAOP mDNS daemon: {e}");
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_mac_prefix_of_instance_name() {
        let name = "5855CA1AE288@Apple TV._raop._tcp.local.";
        assert!(raop_name_matches(name, "58:55:CA:1A:E2:88"));
        assert!(raop_name_matches(name, "58:55:ca:1a:e2:88"));
        assert!(!raop_name_matches(name, "58:55:CA:1A:E2:89"));
        assert!(!raop_name_matches(
            "Apple TV._raop._tcp.local.",
            "58:55:CA:1A:E2:88"
        ));
        assert!(!raop_name_matches(name, ""));
    }
}
