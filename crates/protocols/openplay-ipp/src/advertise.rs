//! mDNS: `_ipp._tcp` with the `_universal` subtype, on the printer's port,
//! with the TXT record of [`crate::printer::Printer::txt`]. The subtype is
//! what, from memory, an iPhone browses for. Untested with an Apple device.

use std::time::Duration;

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
        Self::start_as(IPP_UNIVERSAL, printer, extra)
    }

    /// As [`Advertiser::start`], under another service type: the test below
    /// announces on the real network, and must not look like a printer there.
    fn start_as(
        service_type: &str,
        printer: &Printer,
        extra: &[(String, String)],
    ) -> Result<Self, AdvertiseError> {
        let daemon = ServiceDaemon::new().map_err(|e| AdvertiseError(e.to_string()))?;
        let txt = printer.txt();
        let props: Vec<(&str, &str)> = txt
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .chain(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .collect();
        let host = format!("{}.", printer.host());
        let svc = ServiceInfo::new(
            service_type,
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

/// How long the stop waits for the mDNS daemon to say the goodbye is out.
const GOODBYE_WAIT: Duration = Duration::from_secs(1);
/// mdns-sd sends the goodbye a second time 120 ms after the first.
const GOODBYE_AGAIN: Duration = Duration::from_millis(250);

/// Taking the announcement down tells the network that the printer is gone
/// (records with a life of zero). Without that, other computers keep it for
/// the 75 minutes its records live, and a Linux computer's `cups-browsed`
/// keeps a print queue for it. So this waits, for a quarter of a second and
/// at most two seconds, until the goodbye has left; it blocks the thread
/// that drops it for that long. A program that is killed without dropping
/// this sends no goodbye.
impl Drop for Advertiser {
    fn drop(&mut self) {
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            if done.recv_timeout(GOODBYE_WAIT).is_ok() {
                std::thread::sleep(GOODBYE_AGAIN);
            }
        }
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(GOODBYE_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer::PDF;
    use mdns_sd::ServiceEvent;
    use std::time::Instant;

    /// Not a printer: nothing on the network makes a print queue for this.
    const TEST_TYPE: &str = "_universal._sub._openplay-test._tcp.local.";

    #[test]
    #[ignore = "announces on the real network and needs an interface with multicast"]
    fn stopping_tells_the_network_at_once_that_the_printer_is_gone() {
        let printer = Printer::new("OpenPlay goodbye test", [9; 16], 8631, &[PDF]).unwrap();
        let browser = ServiceDaemon::new().unwrap();
        let events = browser.browse("_openplay-test._tcp.local.").unwrap();
        let advertiser = Advertiser::start_as(TEST_TYPE, &printer, &[]).unwrap();
        let fullname = advertiser.fullname.clone();

        let wait_for = |what: &str, limit: Duration, wanted: &dyn Fn(&ServiceEvent) -> bool| {
            let until = Instant::now() + limit;
            loop {
                let left = until.saturating_duration_since(Instant::now());
                match events.recv_timeout(left) {
                    Ok(event) if wanted(&event) => return,
                    Ok(_) => {}
                    Err(_) => panic!("the browser did not see the printer {what} in {limit:?}"),
                }
            }
        };
        wait_for(
            "appear",
            Duration::from_secs(10),
            &|event| matches!(event, ServiceEvent::ServiceResolved(info) if info.get_fullname() == fullname),
        );
        let stopped = Instant::now();
        drop(advertiser);
        // The record's own life is 75 minutes: only a goodbye removes it now.
        wait_for(
            "go",
            Duration::from_secs(3),
            &|event| matches!(event, ServiceEvent::ServiceRemoved(_, name) if *name == fullname),
        );
        println!("removed {:?} after the stop", stopped.elapsed());
        let _ = browser.shutdown();
    }

    /// What happened on a real network on 30 December 2026: the probe was
    /// killed, nothing was dropped, and other computers kept the printer.
    #[test]
    #[ignore = "announces on the real network and needs an interface with multicast"]
    fn a_printer_that_is_not_taken_down_stays_in_other_computers_lists() {
        let printer = Printer::new("OpenPlay no goodbye test", [8; 16], 8631, &[PDF]).unwrap();
        let browser = ServiceDaemon::new().unwrap();
        let events = browser.browse("_openplay-test._tcp.local.").unwrap();
        let advertiser = Advertiser::start_as(TEST_TYPE, &printer, &[]).unwrap();
        let fullname = advertiser.fullname.clone();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match events
                .recv_timeout(left)
                .expect("the printer did not appear")
            {
                ServiceEvent::ServiceResolved(info) if info.get_fullname() == fullname => break,
                _ => {}
            }
        }
        // Ends the daemon's thread without a goodbye, as a kill does.
        let daemon = advertiser.daemon.clone();
        std::mem::forget(advertiser);
        let _ = daemon.shutdown();
        let until = Instant::now() + Duration::from_secs(5);
        while let Ok(event) = events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if let ServiceEvent::ServiceRemoved(_, name) = event {
                assert_ne!(name, fullname, "removed with no goodbye");
            }
        }
        let _ = browser.shutdown();
    }
}
