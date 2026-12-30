//! mDNS: `_airdrop._tcp` with a random service id and the TXT key `flags`,
//! on the one interface the caller names.
//!
//! Off macOS it is `mdns-sd` with its own sockets, limited to that
//! interface. On macOS our own sockets cannot publish over AWDL, so the
//! system's DNS-SD does it: `/usr/bin/dns-sd -includeAWDL -R ...` runs for
//! as long as the advertiser lives. That registers on the Mac's other
//! interfaces too; the server still listens on the named one only.
//! Never tried with an Apple device.

#[cfg(not(target_os = "macos"))]
use std::net::IpAddr;

/// The DNS-SD service type.
pub const SERVICE_TYPE: &str = "_airdrop._tcp";

/// The `flags` bit "accepts different kinds of files in one transfer".
pub const FLAG_MIXED_TYPES: u32 = 0x08;
/// The `flags` bit "answers `/Discover`". FROM MEMORY, unconfirmed.
pub const FLAG_DISCOVER: u32 = 0x80;
/// What this receiver advertises by default. The bits for links (0x01),
/// DVZip uploads (0x02) and pipelining (0x04) are left out because none of
/// them is built; without the DVZip bit a sender packs the upload with gzip.
pub const DEFAULT_FLAGS: u32 = FLAG_MIXED_TYPES | FLAG_DISCOVER;

/// A new service id: 12 hexadecimal digits from 6 random bytes, as the
/// instance name of the service. It says nothing about this computer.
pub fn random_service_id() -> String {
    let bytes: [u8; 6] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The mDNS daemon or a registration failed; holds the message.
#[derive(Debug, thiserror::Error)]
#[error("mDNS: {0}")]
pub struct AdvertiseError(String);

/// Registered while this lives.
pub struct Advertiser {
    #[cfg(not(target_os = "macos"))]
    daemon: mdns_sd::ServiceDaemon,
    #[cfg(not(target_os = "macos"))]
    fullname: String,
    #[cfg(target_os = "macos")]
    child: std::process::Child,
}

#[cfg(not(target_os = "macos"))]
impl Advertiser {
    /// Registers the service for `id` on `port`, on `interface` only, with
    /// that interface's `addrs`.
    pub fn start(
        interface: &str,
        addrs: &[IpAddr],
        id: &str,
        port: u16,
        flags: u32,
    ) -> Result<Self, AdvertiseError> {
        use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
        let err = |e: mdns_sd::Error| AdvertiseError(e.to_string());
        let daemon = ServiceDaemon::new().map_err(err)?;
        // Every interface off, then the one named back on: the later
        // selection wins.
        daemon.disable_interface(IfKind::All).map_err(err)?;
        daemon
            .enable_interface(IfKind::Name(interface.to_string()))
            .map_err(err)?;
        let host = format!("openplay-{id}.local.");
        let ips: Vec<String> = addrs.iter().map(ToString::to_string).collect();
        let flags = flags.to_string();
        let svc = ServiceInfo::new(
            &format!("{SERVICE_TYPE}.local."),
            id,
            &host,
            ips.join(","),
            port,
            &[("flags", flags.as_str())][..],
        )
        .map_err(err)?;
        let fullname = svc.get_fullname().to_string();
        daemon.register(svc).map_err(err)?;
        Ok(Self { daemon, fullname })
    }
}

#[cfg(target_os = "macos")]
impl Advertiser {
    /// Registers the service for `id` on `port` through the system's DNS-SD,
    /// with the flag that includes AWDL.
    pub fn start(id: &str, port: u16, flags: u32) -> Result<Self, AdvertiseError> {
        use std::process::{Command, Stdio};
        let child = Command::new("/usr/bin/dns-sd")
            .args(["-includeAWDL", "-R", id, SERVICE_TYPE, "local"])
            .arg(port.to_string())
            .arg(format!("flags={flags}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| AdvertiseError(format!("could not run /usr/bin/dns-sd: {e}")))?;
        Ok(Self { child })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = self.daemon.unregister(&self.fullname);
            let _ = self.daemon.shutdown();
        }
        #[cfg(target_os = "macos")]
        {
            // The registration lasts as long as that program runs.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_id_is_twelve_hex_digits_and_not_always_the_same() {
        let a = random_service_id();
        assert_eq!(a.len(), 12);
        assert!(a
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert!((0..8).any(|_| random_service_id() != a));
    }

    #[test]
    fn the_default_flags_do_not_claim_what_is_not_built() {
        // 0x02 would make a sender upload a DVZip archive instead of gzip.
        assert_eq!(DEFAULT_FLAGS & 0x07, 0);
        assert_eq!(DEFAULT_FLAGS, 136);
    }
}
