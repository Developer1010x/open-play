//! Address checks shared by the sender and the receiver.

use std::net::IpAddr;

/// True for an address in a range a VPN hands out: Tailscale's CGNAT IPv4 block
/// `100.64.0.0/10`, or its IPv6 ULA prefix `fd7a:115c:a1e0::/48`.
///
/// The receiver uses it to pick the address to show on its waiting page; the
/// sender uses it to label a receiver reached over a VPN.
pub fn is_tailscale_range(ip: &IpAddr) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn v4(s: &str) -> IpAddr {
        IpAddr::V4(s.parse::<Ipv4Addr>().unwrap())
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
    fn lan_and_link_local_are_not_in_range() {
        for a in ["192.168.1.8", "10.0.0.5", "169.254.1.1", "127.0.0.1"] {
            assert!(!is_tailscale_range(&v4(a)), "{a}");
        }
        let ll6 = IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1));
        assert!(!is_tailscale_range(&ll6));
    }

    #[test]
    fn matches_the_tailscale_ipv6_ula() {
        let ts6 = IpAddr::V6(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0x1234));
        assert!(is_tailscale_range(&ts6));
        let other6 = IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1));
        assert!(!is_tailscale_range(&other6));
    }
}
