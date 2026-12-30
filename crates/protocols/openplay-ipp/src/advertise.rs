//! mDNS: `_ipp._tcp` with the `_universal` subtype, on the printer's port,
//! with the TXT record of [`crate::printer::Printer::txt`]. The subtype is
//! what, from memory, an iPhone browses for. Untested with an Apple device.

use mdns_sd::{ServiceDaemon, ServiceInfo};

use crate::printer::Printer;

/// One registration under this type announces `_ipp._tcp` and the subtype.
const IPP_UNIVERSAL: &str = "_universal._sub._ipp._tcp.local.";

/// Registered while this lives.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

/// The mDNS daemon or the registration failed; holds the message.
#[derive(Debug, thiserror::Error)]
#[error("mDNS: {0}")]
pub struct AdvertiseError(String);

impl Advertiser {
    /// Registers `printer`. `extra` are further TXT pairs, for the probe.
    pub fn start(printer: &Printer, extra: &[(String, String)]) -> Result<Self, AdvertiseError> {
        let daemon = ServiceDaemon::new().map_err(|e| AdvertiseError(e.to_string()))?;
        let txt = printer.txt();
        let props: Vec<(&str, &str)> = txt
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .chain(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .collect();
        let host = format!("{}.", printer.host());
        let svc = ServiceInfo::new(
            IPP_UNIVERSAL,
            printer.name(),
            &host,
            "",
            printer.port(),
            &props[..],
        )
        .map_err(|e| AdvertiseError(e.to_string()))?
        // Without addresses mdns-sd announces nothing (see
        // openplay-discovery's advertiser).
        .enable_addr_auto();
        let fullname = svc.get_fullname().to_string();
        daemon
            .register(svc)
            .map_err(|e| AdvertiseError(e.to_string()))?;
        Ok(Self { daemon, fullname })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}
