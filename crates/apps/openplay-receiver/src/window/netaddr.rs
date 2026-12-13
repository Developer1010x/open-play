//! Finding a VPN address to show on the waiting page (Reach R1).
//!
//! The waiting page already shows the default-route address from a UDP connect
//! trick (`super::local_address`). On a machine on a VPN such as Tailscale or
//! WireGuard that is the LAN address, which is useless to someone on another
//! network. This module enumerates the interfaces and picks the VPN address
//! instead, so a remote person can type it into the sender's "Add by address".
//!
//! Discovery (mDNS) does not cross a VPN, so the cast is still added by address;
//! this only tells the person what that address is. Both machines must be on the
//! same VPN. None of this is confirmed across real networks.

use std::net::IpAddr;

/// This machine's VPN address, if it has one. Enumerates interfaces with
/// `if_addrs` and applies [`pick_vpn_address`].
pub(super) fn vpn_address() -> Option<IpAddr> {
    let addrs = if_addrs::get_if_addrs().ok()?;
    let pairs: Vec<(String, IpAddr)> = addrs
        .into_iter()
        .map(|i| {
            let ip = i.ip();
            (i.name, ip)
        })
        .collect();
    pick_vpn_address(&pairs)
}

/// Picks a VPN address from `(interface name, ip)` pairs, or `None`.
///
/// Preference order:
/// 1. A Tailscale-style address — IPv4 in the CGNAT range `100.64.0.0/10`, or
///    an IPv6 in Tailscale's `fd7a:115c:a1e0::/48` — on any interface. This is
///    the most reliable signal, because the address range itself identifies it.
/// 2. Otherwise, a routable address on an interface whose name looks like a VPN
///    (`tailscale*`, `tun*`, `wg*`, `utun*`, `zt*`).
///
/// Loopback, unspecified and link-local addresses are never returned.
pub(super) fn pick_vpn_address(interfaces: &[(String, IpAddr)]) -> Option<IpAddr> {
    if let Some((_, ip)) = interfaces.iter().find(|(_, ip)| is_tailscale_range(ip)) {
        return Some(*ip);
    }
    interfaces
        .iter()
        .find(|(name, ip)| is_vpn_interface_name(name) && is_routable(ip))
        .map(|(_, ip)| *ip)
}

/// True for an address in a range a VPN hands out: Tailscale's CGNAT IPv4 block
/// `100.64.0.0/10`, or its IPv6 ULA prefix `fd7a:115c:a1e0::/48`.
fn is_tailscale_range(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// True when the interface name is one a VPN typically uses.
fn is_vpn_interface_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["tailscale", "tun", "wg", "utun", "zt"]
        .iter()
        .any(|p| n.starts_with(p))
}

/// Not loopback, unspecified or link-local — something another host could reach.
fn is_routable(ip: &IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => !v4.is_link_local(),
        // IPv6 link-local is fe80::/10.
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn v4(s: &str) -> IpAddr {
        IpAddr::V4(s.parse::<Ipv4Addr>().unwrap())
    }

    #[test]
    fn picks_the_cgnat_address_over_the_lan_one() {
        let ifs = vec![
            ("eth0".to_string(), v4("192.168.1.8")),
            ("tailscale0".to_string(), v4("100.101.102.103")),
        ];
        assert_eq!(pick_vpn_address(&ifs), Some(v4("100.101.102.103")));
    }

    #[test]
    fn cgnat_range_matches_only_64_to_127() {
        assert!(is_tailscale_range(&v4("100.64.0.1")));
        assert!(is_tailscale_range(&v4("100.127.255.254")));
        // 100.0.x and 100.128.x are ordinary public addresses, not CGNAT.
        assert!(!is_tailscale_range(&v4("100.63.0.1")));
        assert!(!is_tailscale_range(&v4("100.128.0.1")));
    }

    #[test]
    fn falls_back_to_a_vpn_named_interface() {
        let ifs = vec![
            ("eth0".to_string(), v4("10.0.0.5")),
            ("wg0".to_string(), v4("10.9.9.1")),
        ];
        assert_eq!(pick_vpn_address(&ifs), Some(v4("10.9.9.1")));
    }

    #[test]
    fn lan_only_returns_none() {
        let ifs = vec![
            ("eth0".to_string(), v4("192.168.1.8")),
            ("lo".to_string(), v4("127.0.0.1")),
        ];
        assert_eq!(pick_vpn_address(&ifs), None);
    }

    #[test]
    fn a_cgnat_address_wins_even_on_a_plainly_named_interface() {
        // Tailscale on macOS uses utunN; the range still identifies it, and even
        // an oddly named interface in the range should be picked.
        let ifs = vec![("en0".to_string(), v4("100.90.80.70"))];
        assert_eq!(pick_vpn_address(&ifs), Some(v4("100.90.80.70")));
    }

    #[test]
    fn a_vpn_named_loopback_or_linklocal_is_not_returned() {
        let ifs = vec![
            (
                "tun0".to_string(),
                IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            ),
            ("tun1".to_string(), v4("127.0.0.1")),
        ];
        assert_eq!(pick_vpn_address(&ifs), None);
    }

    #[test]
    fn matches_the_tailscale_ipv6_ula() {
        let ts6 = IpAddr::V6(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0x1234));
        assert!(is_tailscale_range(&ts6));
        let other6 = IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1));
        assert!(!is_tailscale_range(&other6));
    }
}
