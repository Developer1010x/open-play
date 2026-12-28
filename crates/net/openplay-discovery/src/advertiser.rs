//! `ReceiverAdvertiser`: registers this receiver's `_openplay._tcp` service over
//! mDNS, and unregisters it.
use mdns_sd::{ServiceDaemon, ServiceInfo};
use tracing::{error, info};

#[cfg(target_os = "linux")]
use crate::address::is_virtual_interface;
use crate::{record::TxtRecord, DiscoveryError, SERVICE_TYPE};

/// Advertises this receiver on the local network over mDNS.
pub struct ReceiverAdvertiser {
    daemon: ServiceDaemon,
    instance_name: String,
}

impl ReceiverAdvertiser {
    /// Creates a new advertiser and registers the service.
    pub fn new(txt_record: &TxtRecord) -> Result<Self, DiscoveryError> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| DiscoveryError::Mdns(format!("Failed to create mDNS daemon: {e}")))?;

        // Not on Docker bridges and the like: their addresses mean nothing to a
        // sender on the real network, which would wait for each to time out.
        #[cfg(target_os = "linux")]
        for name in virtual_interfaces() {
            if let Err(e) = daemon.disable_interface(mdns_sd::IfKind::Name(name.clone())) {
                // Only costs the sender a few seconds, so go on.
                tracing::warn!(%e, interface = %name, "Could not leave an interface out of mDNS");
            }
        }

        let instance_name = format!(
            "{}.{}",
            instance_label(&txt_record.display_name),
            SERVICE_TYPE
        );
        let host_name = host_name(
            &hostname::get()
                .map(|h| h.to_string_lossy().to_string())
                .unwrap_or_default(),
        );

        let properties = txt_record.to_properties();
        let props: Vec<(&str, &str)> = properties
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let service = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_label(&txt_record.display_name),
            &host_name,
            // We give no address here. `enable_addr_auto` below fills in all interface
            // addresses at registration time.
            "",
            txt_record.port,
            &props[..],
        )
        .map_err(|e| DiscoveryError::Registration(format!("Failed to create service info: {e}")))?
        // Without this the address set remains empty, and mdns-sd then does not
        // announce the service or reply to a sender's query. It fails silently, even
        // after `register` has returned Ok. The receiver's own log says registered but
        // no sender can see it. So this call is a must, not an optimisation.
        .enable_addr_auto();

        daemon.register(service).map_err(|e| {
            DiscoveryError::Registration(format!("Failed to register service: {e}"))
        })?;

        info!(
            name = %txt_record.display_name,
            port = txt_record.port,
            "mDNS service registered"
        );

        Ok(Self {
            daemon,
            instance_name,
        })
    }

    /// Unregisters the mDNS service.
    pub fn stop(&self) {
        if let Err(e) = self.daemon.unregister(&self.instance_name) {
            error!("Failed to unregister mDNS service: {e}");
        } else {
            info!("mDNS service unregistered");
        }
    }
}

impl Drop for ReceiverAdvertiser {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Container and virtual-machine interfaces on this host, read from sysfs.
#[cfg(target_os = "linux")]
fn virtual_interfaces() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_virtual_interface(name))
        .collect()
}

/// The service's instance name for `display_name`: the same, without dots.
///
/// The mDNS library does not escape a dot, so "MacBook.local" would become two
/// labels. Such a record breaks the rules of DNS-SD (RFC 6763, section 4.1),
/// and Android and macOS drop it: the receiver is then in nobody's list there.
/// The true name still travels in the `dn` TXT key.
fn instance_label(display_name: &str) -> String {
    let name = display_name.strip_suffix(".local").unwrap_or(display_name);
    let label = name.replace('.', "-");
    if label.trim().is_empty() {
        "OpenPlay".to_string()
    } else {
        label
    }
}

/// `<hostname>.local.`: macOS's own host name already ends in `.local`, and a
/// name with a domain keeps only its first part.
fn host_name(hostname: &str) -> String {
    let first = hostname.split('.').next().unwrap_or_default();
    let first = if first.is_empty() { "openplay" } else { first };
    format!("{first}.local.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_name_is_one_label() {
        assert_eq!(instance_label("Ss-MacBook-Air.local"), "Ss-MacBook-Air");
        assert_eq!(instance_label("Room 2.14"), "Room 2-14");
        assert_eq!(instance_label("Living Room"), "Living Room");
        assert_eq!(instance_label(".local"), "OpenPlay");
    }

    #[test]
    fn a_host_name_ends_in_local_once() {
        assert_eq!(host_name("Ss-MacBook-Air.local"), "Ss-MacBook-Air.local.");
        assert_eq!(host_name("board"), "board.local.");
        assert_eq!(host_name("pc.example.org"), "pc.local.");
        assert_eq!(host_name(""), "openplay.local.");
    }
}
