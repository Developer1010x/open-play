//! Sorting of the addresses which mDNS reports for a discovered receiver.
//!
//! `mdns_sd::ServiceInfo::get_addresses` returns a `&HashSet<IpAddr>`. So the
//! order of a receiver's addresses is not just unsorted, it is random and changes
//! between advertisements of the same service. Callers that connect to the first
//! address were therefore dialling a different one each time a record refreshed.
//!
//! We sort while collecting, so that the order is stable and the likelier
//! addresses come first. The first one is still not guaranteed to be reachable
//! (Docker bridge addresses can sort ahead of the LAN address), so callers should
//! try all of them.

use std::net::IpAddr;

/// Connectability rank, lower is better.
///
/// Link-local is ranked below loopback because we advertise no zone index and
/// cannot rebuild one, so `fe80::1` cannot be dialled at all. Loopback at least
/// connects (to the wrong host, for a remote receiver), so it is still ranked
/// below any routable address.
fn rank(ip: &IpAddr) -> u8 {
    let (loopback, link_local, unspecified) = match ip {
        IpAddr::V4(v4) => (v4.is_loopback(), v4.is_link_local(), v4.is_unspecified()),
        // `Ipv6Addr::is_unicast_link_local` is not yet stable, so check fe80::/10
        // ourselves.
        IpAddr::V6(v6) => (
            v6.is_loopback(),
            (v6.segments()[0] & 0xffc0) == 0xfe80,
            v6.is_unspecified(),
        ),
    };

    if unspecified {
        return 4;
    }
    if link_local {
        return 3;
    }
    if loopback {
        return 2;
    }
    // Routable. Prefer IPv4: every receiver we target which is reachable over IPv6
    // is also reachable over IPv4, and IPv4 needs no scope handling.
    match ip {
        IpAddr::V4(_) => 0,
        IpAddr::V6(_) => 1,
    }
}

/// Names of the network interfaces which container tools and virtual machines
/// create on a host. Their addresses (`172.17.0.1` for Docker) only mean
/// something on that host, so a receiver should not announce them: a sender on
/// the real network would dial each one and wait for it to time out.
///
/// A plain `br0` is left alone, since it can be a real bridge to the LAN; only
/// the prefixes which these tools use are matched.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn is_virtual_interface(name: &str) -> bool {
    const PREFIXES: [&str; 9] = [
        "docker", "br-", "veth", "virbr", "lxcbr", "lxdbr", "cni", "podman", "flannel",
    ];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Keeps only addresses we could really dial: drops unspecified, loopback and
/// multicast ones, and IPv6 link-local (mDNS gives no zone index, so it
/// cannot be dialled and could only point at the wrong interface). Then sorts.
pub fn usable_addresses(addrs: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = addrs
        .into_iter()
        .filter(|ip| {
            !ip.is_unspecified()
                && !ip.is_loopback()
                && !ip.is_multicast()
                && !matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80)
        })
        .collect();
    sort_by_connectability(&mut out);
    out
}

/// Sorts discovered addresses, most connectable first.
///
/// If rank is same, the address value decides, so that the result is the same on
/// every run. The `HashSet` iteration order alone does not give that.
pub fn sort_by_connectability(addrs: &mut [IpAddr]) {
    addrs.sort_by_key(|ip| (rank(ip), *ip));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_addresses_are_dropped() {
        let raw = [
            "0.0.0.0",
            "::",
            "127.0.0.1",
            "::1",
            "224.0.0.251",
            "ff02::fb",
            "fe80::1",
            "192.168.1.5",
            "169.254.3.3",
        ];
        let got = usable_addresses(raw.iter().map(|s| s.parse().unwrap()));
        let want: Vec<IpAddr> = ["192.168.1.5", "169.254.3.3"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(got.len(), 2);
        assert!(want.iter().all(|w| got.contains(w)));
    }

    #[test]
    fn container_and_vm_interfaces_are_recognised() {
        for name in [
            "docker0",
            "br-3f9a1c2d4e5b",
            "veth1a2b3c",
            "virbr0",
            "lxcbr0",
            "lxdbr0",
            "cni0",
            "podman1",
            "flannel.1",
        ] {
            assert!(is_virtual_interface(name), "{name}");
        }
    }

    #[test]
    fn real_interfaces_are_kept() {
        for name in [
            "wlp3s0",
            "eth0",
            "enp4s0",
            "wlan0",
            "br0",
            "bond0",
            "tailscale0",
            "lo",
        ] {
            assert!(!is_virtual_interface(name), "{name}");
        }
    }

    fn ips(raw: &[&str]) -> Vec<IpAddr> {
        raw.iter().map(|s| s.parse().unwrap()).collect()
    }

    #[test]
    fn routable_ipv4_wins() {
        // The exact set which this machine advertised for itself, in one of the orders
        // actually seen.
        let mut a = ips(&[
            "fe80::1",
            "::1",
            "fe80::1427:c2c8:a235:a115",
            "127.0.0.1",
            "192.168.0.97",
        ]);
        sort_by_connectability(&mut a);
        assert_eq!(a[0], "192.168.0.97".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn link_local_ranks_below_loopback() {
        let mut a = ips(&["fe80::1", "127.0.0.1"]);
        sort_by_connectability(&mut a);
        assert_eq!(a, ips(&["127.0.0.1", "fe80::1"]));
    }

    #[test]
    fn routable_ipv6_beats_loopback_and_link_local() {
        let mut a = ips(&["fe80::1", "::1", "2001:db8::1"]);
        sort_by_connectability(&mut a);
        assert_eq!(a[0], "2001:db8::1".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn ipv4_preferred_over_routable_ipv6() {
        let mut a = ips(&["2001:db8::1", "192.168.0.97"]);
        sort_by_connectability(&mut a);
        assert_eq!(a[0], "192.168.0.97".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn ipv4_link_local_is_demoted_too() {
        let mut a = ips(&["169.254.1.1", "192.168.0.97"]);
        sort_by_connectability(&mut a);
        assert_eq!(a, ips(&["192.168.0.97", "169.254.1.1"]));
    }

    /// Every permutation of the observed set must give the same first address. That
    /// is the main point.
    #[test]
    fn ordering_is_stable_whatever_the_hashset_yielded() {
        let base = ips(&["fe80::1", "::1", "127.0.0.1", "192.168.0.97"]);
        let mut sorted: Option<Vec<IpAddr>> = None;
        for rotate in 0..base.len() {
            let mut a = base.clone();
            a.rotate_left(rotate);
            sort_by_connectability(&mut a);
            match &sorted {
                None => sorted = Some(a),
                Some(first) => assert_eq!(first, &a),
            }
        }
    }

    #[test]
    fn empty_and_single_are_fine() {
        let mut none: Vec<IpAddr> = vec![];
        sort_by_connectability(&mut none);
        assert!(none.is_empty());

        let mut one = ips(&["fe80::1"]);
        sort_by_connectability(&mut one);
        assert_eq!(one, ips(&["fe80::1"]));
    }

    /// The ordering which made two-machine casting fail, recorded as a fact and not
    /// as a preference.
    ///
    /// This machine advertised exactly this set: a Docker bridge, a Compose bridge
    /// and the real wireless address. All three are routable IPv4, so `rank` is 0
    /// for all, and the numeric value decides. That puts `172.17.0.1` first and the
    /// only address reachable from outside last.
    ///
    /// Ranking cannot fix this. The sender's own `docker0` is also `172.17.0.1/16`,
    /// so "prefer same subnet" also picks the wrong one, and "prefer 192.168/16" is
    /// wrong on every 10.x office LAN. The fix is that the caller tries all of them
    /// and the pinned certificate decides. So this test checks the ordering which the
    /// caller has to handle, not an ordering that is safe to dial blindly.
    #[test]
    fn bridge_addresses_still_sort_ahead_of_the_real_lan_address() {
        let mut a = ips(&["192.168.1.10", "172.17.0.1", "172.18.0.1"]);
        sort_by_connectability(&mut a);
        assert_eq!(
            a,
            ips(&["172.17.0.1", "172.18.0.1", "192.168.1.10"]),
            "if this ever changes, the caller may no longer need to try every address"
        );
        assert_ne!(
            a[0],
            "192.168.1.10".parse::<IpAddr>().unwrap(),
            "sorting alone does not make the first address the dialable one"
        );
    }
}
