//! `ReceiverBrowser`: finds OpenPlay receivers over mDNS. A record without a
//! usable address, port or valid certificate fingerprint is not reported.
use mdns_sd::{HostnameResolutionEvent, ServiceDaemon, ServiceEvent};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};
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

/// How long one lookup of a receiver's address goes on. mdns-sd asks at 0, 1 and
/// 3 seconds in this time.
const LOOKUP_TIME: Duration = Duration::from_secs(5);
/// Most address lookups at one time. Host names come from the network, so a
/// flood of them must not start a thread each.
const MAX_LOOKUPS: usize = 16;

/// Why a record is not offered as a receiver.
#[derive(Debug, PartialEq, Eq)]
enum Rejected {
    /// Nothing wrong so far, but the TXT record or a usable address has not
    /// arrived yet.
    Incomplete,
    /// Something in it is wrong, and more records will not help.
    Invalid(&'static str),
}

/// Builds a receiver from a resolved mDNS record, validating everything the
/// network told us in one place. An `Err` means the receiver is not castable:
/// no usable port or address, or a missing/malformed certificate fingerprint
/// (without a valid one the sender could not pin TLS).
fn receiver_from_parts(
    fullname: &str,
    props: &[(String, String)],
    addrs: impl IntoIterator<Item = IpAddr>,
    port: u16,
) -> Result<ReceiverInfo, Rejected> {
    if props.is_empty() {
        return Err(Rejected::Incomplete);
    }
    let txt = TxtRecord::from_properties(props).ok_or(Rejected::Invalid("bad TXT record"))?;
    if !is_valid_fingerprint(&txt.fingerprint) {
        return Err(Rejected::Invalid("no valid certificate fingerprint"));
    }
    if port == 0 {
        return Err(Rejected::Invalid("port is 0"));
    }
    let addresses = crate::address::usable_addresses(addrs);
    if addresses.is_empty() {
        return Err(Rejected::Incomplete);
    }
    Ok(ReceiverInfo {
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

/// True if a lookup of `host` should start now: none is running for it, and not
/// too many are running for others. Notes the start in `running`.
fn lookup_due(running: &mut HashMap<String, Instant>, host: &str, now: Instant) -> bool {
    running.retain(|_, started| now.duration_since(*started) <= LOOKUP_TIME);
    if running.contains_key(host) || running.len() >= MAX_LOOKUPS {
        return false;
    }
    running.insert(host.to_string(), now);
    true
}

/// Asks the network for the addresses of `host`. When one arrives, mdns-sd sends
/// `ServiceResolved` again, now with that address.
///
/// Waiting is not enough. A receiver with mdns-sd answers from each of its
/// sockets on its own, so its IPv6 link-local addresses and its IPv4 address come
/// in separate packets. If the IPv4 one is lost, our repeated browse query lists
/// the service as a known answer, the receiver stays silent, and mdns-sd does
/// not ask by itself because it already has some address.
fn look_up_addresses(daemon: &ServiceDaemon, host: &str) {
    let events = match daemon.resolve_hostname(host, Some(LOOKUP_TIME.as_millis() as u64)) {
        Ok(events) => events,
        Err(e) => {
            debug!(%host, "Could not look up the receiver's address: {e}");
            return;
        }
    };
    // The events are not needed, but the channel is bounded and mdns-sd blocks
    // when it is full, so someone must read them.
    let drain = std::thread::Builder::new()
        .name("mdns-lookup".to_string())
        .spawn(move || {
            for event in events {
                if matches!(event, HostnameResolutionEvent::SearchStopped(_)) {
                    break;
                }
            }
        });
    if let Err(e) = drain {
        debug!("Could not start the address lookup thread: {e}");
    }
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
        let lookup_daemon = daemon.clone();

        // Start a thread to process mDNS events and forward them
        std::thread::Builder::new()
            .name("mdns-browser".to_string())
            .spawn(move || {
                let mut lookups = HashMap::new();
                for event in receiver {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let props: Vec<(String, String)> = info
                                .get_properties()
                                .iter()
                                .map(|p| (p.key().to_string(), p.val_str().to_string()))
                                .collect();

                            let receiver_info = match receiver_from_parts(
                                info.get_fullname(),
                                &props,
                                info.get_addresses().iter().copied(),
                                info.get_port(),
                            ) {
                                Ok(receiver_info) => receiver_info,
                                Err(Rejected::Incomplete) => {
                                    debug!(
                                        name = %info.get_fullname(),
                                        addr = ?info.get_addresses(),
                                        "Receiver record is not complete yet"
                                    );
                                    let host = info.get_hostname();
                                    if lookup_due(&mut lookups, host, Instant::now()) {
                                        look_up_addresses(&lookup_daemon, host);
                                    }
                                    continue;
                                }
                                Err(Rejected::Invalid(reason)) => {
                                    warn!(
                                        name = %info.get_fullname(),
                                        reason,
                                        "Ignoring invalid receiver record"
                                    );
                                    continue;
                                }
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

    fn build(p: &[(String, String)], addr: &str, port: u16) -> Result<ReceiverInfo, Rejected> {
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
        assert!(build(&props("x", ""), "192.168.1.9", 7290).is_err());
        assert!(build(&props("x", "AA:BB"), "192.168.1.9", 7290).is_err());
        let p = vec![("v".into(), "2".into()), ("dn".into(), "x".into())];
        assert!(build(&p, "192.168.1.9", 7290).is_err());
    }

    #[test]
    fn port_zero_and_unusable_addresses_are_rejected() {
        assert!(build(&props("x", FP), "192.168.1.9", 0).is_err());
        for bad in ["0.0.0.0", "127.0.0.1", "224.0.0.1", "fe80::1", "::"] {
            assert!(build(&props("x", FP), bad, 7290).is_err(), "{bad}");
        }
    }

    /// Seen on 29 December 2026: a Mac's link-local addresses came in one packet
    /// and its IPv4 address in another, which was late or lost.
    #[test]
    fn a_record_with_only_link_local_addresses_is_incomplete_not_invalid() {
        let from = |p: &[(String, String)], addrs: &[&str]| {
            let addrs = addrs.iter().map(|a| a.parse().unwrap());
            receiver_from_parts("Mac._openplay._tcp.local.", p, addrs, 7290)
        };
        let good = props("Mac.local", FP);
        let first = ["fe80::1", "fe80::aec3:90df:83a8:c062"];
        assert_eq!(from(&good, &first).unwrap_err(), Rejected::Incomplete);
        assert_eq!(from(&good, &[]).unwrap_err(), Rejected::Incomplete);
        assert_eq!(
            from(&[], &["192.168.1.6"]).unwrap_err(),
            Rejected::Incomplete
        );

        let whole = from(&good, &["fe80::1", "192.168.1.6"]).unwrap();
        assert_eq!(whole.addresses, ["192.168.1.6".parse::<IpAddr>().unwrap()]);

        // A bad fingerprint is invalid whatever the addresses are.
        for addrs in [&first[..], &["192.168.1.6"]] {
            assert!(matches!(
                from(&props("Mac.local", "AA:BB"), addrs),
                Err(Rejected::Invalid(_))
            ));
        }
    }

    #[test]
    fn address_lookups_are_not_repeated_while_running_and_are_bounded() {
        let mut running = HashMap::new();
        let start = Instant::now();
        assert!(lookup_due(&mut running, "mac.local.", start));
        assert!(!lookup_due(&mut running, "mac.local.", start));
        for i in 1..MAX_LOOKUPS {
            assert!(lookup_due(&mut running, &format!("h{i}.local."), start));
        }
        assert!(!lookup_due(&mut running, "one-more.local.", start));

        let later = start + LOOKUP_TIME + Duration::from_millis(1);
        assert!(lookup_due(&mut running, "mac.local.", later));
        assert_eq!(running.len(), 1);
    }
}
