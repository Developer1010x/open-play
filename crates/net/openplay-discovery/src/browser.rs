//! `ReceiverBrowser`: finds OpenPlay receivers over mDNS. A record without a
//! usable address, port or valid certificate fingerprint is not reported.
use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::net::IpAddr;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::record::{clean_display_name, instance_name, is_valid_fingerprint};
use crate::{record::TxtRecord, DiscoveryError, DiscoveryEvent, SERVICE_TYPE};

/// Information about a discovered receiver on the network.
#[derive(Debug, Clone)]
pub struct ReceiverInfo {
    /// Service instance name.
    pub name: String,
    /// Human-readable display name.
    pub display_name: String,
    /// IP addresses of the receiver.
    pub addresses: Vec<IpAddr>,
    /// Signaling port.
    pub port: u16,
    /// Certificate fingerprint.
    pub fingerprint: String,
    /// Supported video codecs.
    pub video_codecs: Vec<String>,
    /// Maximum resolution.
    pub resolution: String,
    /// Maximum framerate.
    pub max_fps: u32,
}

/// Builds a receiver from a resolved mDNS record, validating everything the
/// network told us in one place. `None` means the receiver is not castable:
/// no usable port or address, or a missing/malformed certificate fingerprint
/// (without a valid one the sender could not pin TLS).
fn receiver_from_parts(
    fullname: &str,
    props: &[(String, String)],
    addrs: impl IntoIterator<Item = IpAddr>,
    port: u16,
) -> Option<ReceiverInfo> {
    let txt = TxtRecord::from_properties(props)?;
    let addresses = crate::address::usable_addresses(addrs);
    if port == 0 || addresses.is_empty() || !is_valid_fingerprint(&txt.fingerprint) {
        return None;
    }
    Some(ReceiverInfo {
        name: fullname.to_string(),
        display_name: clean_display_name(&txt.display_name, instance_name(fullname)),
        addresses,
        port,
        fingerprint: txt.fingerprint,
        video_codecs: txt.video_codecs.split(',').map(str::to_string).collect(),
        resolution: txt.resolution,
        max_fps: txt.max_fps,
    })
}

/// Browses the network for OpenPlay receivers via mDNS.
pub struct ReceiverBrowser {
    daemon: ServiceDaemon,
}

impl ReceiverBrowser {
    /// Creates a new browser and starts scanning for receivers.
    ///
    /// Discovery events are sent to the returned channel.
    pub fn start() -> Result<(Self, mpsc::Receiver<DiscoveryEvent>), DiscoveryError> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| DiscoveryError::Mdns(format!("Failed to create mDNS daemon: {e}")))?;

        let receiver = daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| DiscoveryError::Mdns(format!("Failed to browse: {e}")))?;

        let (tx, rx) = mpsc::channel(32);

        // Start a thread to process mDNS events and forward them
        std::thread::Builder::new()
            .name("mdns-browser".to_string())
            .spawn(move || {
                for event in receiver {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let props: Vec<(String, String)> = info
                                .get_properties()
                                .iter()
                                .map(|p| (p.key().to_string(), p.val_str().to_string()))
                                .collect();

                            let Some(receiver_info) = receiver_from_parts(
                                info.get_fullname(),
                                &props,
                                info.get_addresses().iter().copied(),
                                info.get_port(),
                            ) else {
                                warn!(name = %info.get_fullname(), "Ignoring invalid receiver record");
                                continue;
                            };

                            info!(
                                name = %receiver_info.display_name,
                                addr = ?receiver_info.addresses,
                                port = receiver_info.port,
                                "Receiver found"
                            );

                            if tx
                                .blocking_send(DiscoveryEvent::ReceiverFound(receiver_info))
                                .is_err()
                            {
                                debug!("Discovery event channel closed");
                                break;
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, name) => {
                            info!(name = %name, "Receiver lost");
                            if tx
                                .blocking_send(DiscoveryEvent::ReceiverLost {
                                    name: name.to_string(),
                                })
                                .is_err()
                            {
                                debug!("Discovery event channel closed");
                                break;
                            }
                        }
                        ServiceEvent::SearchStarted(_) => {
                            debug!("mDNS search started");
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| DiscoveryError::Mdns(format!("Failed to spawn browser thread: {e}")))?;

        info!("Receiver browser started");

        Ok((Self { daemon }, rx))
    }

    /// Stops browsing for receivers.
    pub fn stop(&self) {
        if let Err(e) = self.daemon.stop_browse(SERVICE_TYPE) {
            error!("Failed to stop mDNS browse: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99";

    fn props(dn: &str, fp: &str) -> Vec<(String, String)> {
        vec![
            ("v".into(), "2".into()),
            ("dn".into(), dn.into()),
            ("fp".into(), fp.into()),
        ]
    }

    fn build(p: &[(String, String)], addr: &str, port: u16) -> Option<ReceiverInfo> {
        receiver_from_parts(
            "Board._openplay._tcp.local.",
            p,
            [addr.parse().unwrap()],
            port,
        )
    }

    #[test]
    fn a_good_record_is_accepted_and_name_cleaned() {
        let r = build(&props("\u{202E}Room 1\u{200B}", FP), "192.168.1.9", 7290).unwrap();
        assert_eq!(r.display_name, "Room 1");
        assert_eq!(r.fingerprint, FP);
    }

    #[test]
    fn empty_name_uses_instance_name() {
        let r = build(&props("\u{200B}", FP), "192.168.1.9", 7290).unwrap();
        assert_eq!(r.display_name, "Board");
    }

    #[test]
    fn missing_or_bad_fingerprint_is_not_castable() {
        assert!(build(&props("x", ""), "192.168.1.9", 7290).is_none());
        assert!(build(&props("x", "AA:BB"), "192.168.1.9", 7290).is_none());
        let p = vec![("v".into(), "2".into()), ("dn".into(), "x".into())];
        assert!(build(&p, "192.168.1.9", 7290).is_none());
    }

    #[test]
    fn port_zero_and_unusable_addresses_are_rejected() {
        assert!(build(&props("x", FP), "192.168.1.9", 0).is_none());
        for bad in ["0.0.0.0", "127.0.0.1", "224.0.0.1", "fe80::1", "::"] {
            assert!(build(&props("x", FP), bad, 7290).is_none(), "{bad}");
        }
    }
}
