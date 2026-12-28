//! mDNS: `_airplay._tcp` and `_raop._tcp` on the control port, with the TXT
//! records of [`crate::txt`] (UxPlay: `dnssd_register_airplay` and
//! `dnssd_register_raop`). Untested with an Apple device.

use mdns_sd::{ServiceDaemon, ServiceInfo as MdnsInfo};

use crate::txt::ServiceInfo;

const AIRPLAY: &str = "_airplay._tcp.local.";
const RAOP: &str = "_raop._tcp.local.";

/// Registered while this lives.
pub struct Advertiser {
    daemon: ServiceDaemon,
    names: Vec<String>,
}

/// The mDNS daemon or a registration failed; holds the message.
#[derive(Debug, thiserror::Error)]
#[error("mDNS: {0}")]
pub struct AdvertiseError(String);

impl Advertiser {
    /// Registers `_airplay._tcp` and `_raop._tcp` for `info` on `port`.
    pub fn start(info: &ServiceInfo, port: u16) -> Result<Self, AdvertiseError> {
        let daemon = ServiceDaemon::new().map_err(|e| AdvertiseError(e.to_string()))?;
        let id: String = info.device_id.iter().map(|b| format!("{b:02x}")).collect();
        let host = format!("openplay-{id}.local.");
        let mut names = Vec::new();
        for (ty, instance, txt) in [
            (AIRPLAY, info.name.clone(), info.airplay_txt()),
            (RAOP, info.raop_instance(), info.raop_txt()),
        ] {
            let props: Vec<(&str, &str)> = txt.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let svc = MdnsInfo::new(ty, &instance, &host, "", port, &props[..])
                .map_err(|e| AdvertiseError(e.to_string()))?
                // Without addresses mdns-sd announces nothing (see
                // openplay-discovery's advertiser).
                .enable_addr_auto();
            names.push(svc.get_fullname().to_string());
            daemon
                .register(svc)
                .map_err(|e| AdvertiseError(e.to_string()))?;
        }
        Ok(Self { daemon, names })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        for n in &self.names {
            let _ = self.daemon.unregister(n);
        }
        let _ = self.daemon.shutdown();
    }
}
