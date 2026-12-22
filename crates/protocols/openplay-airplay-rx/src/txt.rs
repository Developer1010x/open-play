//! What the receiver says about itself: the `_airplay._tcp` and `_raop._tcp`
//! TXT records (UxPlay: `lib/dnssd.c`, `lib/dnssdint.h`), also sent inside
//! `GET /info`.
//!
//! Values are UxPlay's with `-pin` (on-screen code, legacy pairing on), no
//! HLS and no HEVC. [`FEATURES`] is checked in a test against the feature
//! bits `uxplay.cpp` sets, read from its source.

/// AirPlay feature bits (`uxplay.cpp` with `-pin`, no `-hls`, no `-h265`).
pub const FEATURES: u64 = 0x5a7f_fee6;
/// `GLOBAL_MODEL` and `GLOBAL_VERSION` in `lib/global.h`.
pub const MODEL: &str = "AppleTV3,2";
pub const SOURCE_VERSION: &str = "220.68";
/// `AIRPLAY_PI` in `lib/dnssdint.h`.
pub const PI: &str = "2e388006-13ba-4041-9a67-25dd4a43d536";

/// The receiver's identity on the network.
#[derive(Debug, Clone)]
pub struct ServiceInfo {
    /// The name shown on the iPhone.
    pub name: String,
    /// A stable 6-byte id (UxPlay uses a MAC address; any stable value works,
    /// and a random one stored by the app leaks nothing).
    pub device_id: [u8; 6],
    /// The Ed25519 public key ([`crate::pairing::Identity::public`]).
    pub pk: [u8; 32],
}

fn hex(b: &[u8], upper: bool) -> String {
    b.iter()
        .map(|x| {
            if upper {
                format!("{x:02X}")
            } else {
                format!("{x:02x}")
            }
        })
        .collect()
}

impl ServiceInfo {
    /// `aa:bb:cc:dd:ee:ff` (`utils_hwaddr_airplay`).
    pub fn device_id_string(&self) -> String {
        self.device_id
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    fn features_string() -> String {
        format!("0x{:X},0x{:X}", FEATURES & 0xffff_ffff, FEATURES >> 32)
    }

    /// `_raop._tcp` instance name: `AABBCCDDEEFF@name` (`utils_hwaddr_raop`).
    pub fn raop_instance(&self) -> String {
        format!("{}@{}", hex(&self.device_id, true), self.name)
    }

    /// `dnssd_register_airplay`, `pin_pw = 1`.
    pub fn airplay_txt(&self) -> Vec<(&'static str, String)> {
        vec![
            ("deviceid", self.device_id_string()),
            ("features", Self::features_string()),
            ("pw", "true".into()),
            ("flags", "0x4".into()),
            ("model", MODEL.into()),
            ("pk", hex(&self.pk, false)),
            ("pi", PI.into()),
            ("srcvers", SOURCE_VERSION.into()),
            ("vv", "2".into()),
        ]
    }

    /// `dnssd_register_raop`, `pin_pw = 1`. UxPlay sets `sf` twice; the
    /// second value (`RAOP_SF`, "0x4") is the one that stays.
    pub fn raop_txt(&self) -> Vec<(&'static str, String)> {
        vec![
            ("ch", "2".into()),
            ("cn", "0,1,2,3".into()),
            ("da", "true".into()),
            ("et", "0,3,5".into()),
            ("vv", "2".into()),
            ("ft", Self::features_string()),
            ("am", MODEL.into()),
            ("md", "0,1,2".into()),
            ("rhd", "5.6.0.0".into()),
            ("pw", "true".into()),
            ("sr", "44100".into()),
            ("ss", "16".into()),
            ("sv", "false".into()),
            ("tp", "UDP".into()),
            ("txtvers", "1".into()),
            ("sf", "0x4".into()),
            ("vs", SOURCE_VERSION.into()),
            ("vn", "65537".into()),
            ("pk", hex(&self.pk, false)),
        ]
    }
}

/// DNS TXT wire format: each `key=value` behind its length byte. Entries over
/// 255 bytes are left out (none of ours are).
pub fn encode(records: &[(&str, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in records {
        let e = format!("{k}={v}");
        if let Ok(n) = u8::try_from(e.len()) {
            out.push(n);
            out.extend_from_slice(e.as_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEATURES is what uxplay.cpp sets, bit by bit, with `-pin` and without
    /// `-hls` and `-h265` (the three bits it sets from options).
    #[test]
    fn features_match_uxplay_cpp() {
        let src = include_str!("../../../../third_party/uxplay/uxplay.cpp");
        let mut f: u64 = 0;
        let mut seen = 0;
        for line in src.lines() {
            let l = line.trim();
            let Some(rest) = l.strip_prefix("dnssd_set_airplay_features(dnssd,") else {
                continue;
            };
            let Some(args) = rest.split_once(");").map(|(a, _)| a) else {
                continue;
            };
            let mut it = args.splitn(2, ',').map(str::trim);
            let (Some(bit), Some(val)) = (it.next(), it.next()) else {
                continue;
            };
            let Ok(bit) = bit.parse::<u32>() else {
                continue;
            };
            let val = match val {
                "0" => false,
                "1" => true,
                "(int) hls_support" | "(int) h265_support" => false,
                "(int) setup_legacy_pairing" => true, // -pin turns it on
                other => panic!("unexpected feature value {other}"),
            };
            if val {
                f |= 1 << bit;
            } else {
                f &= !(1 << bit);
            }
            seen += 1;
        }
        assert!(seen >= 60, "only {seen} feature lines found");
        assert_eq!(f, FEATURES);
    }

    #[test]
    fn strings() {
        let s = ServiceInfo {
            name: "Board".into(),
            device_id: [0xaa, 0x0b, 0, 1, 2, 0xff],
            pk: [0xab; 32],
        };
        assert_eq!(s.device_id_string(), "aa:0b:00:01:02:ff");
        assert_eq!(s.raop_instance(), "AA0B000102FF@Board");
        assert!(s
            .airplay_txt()
            .contains(&("features", "0x5A7FFEE6,0x0".into())));
        let enc = encode(&[("a", "b".into()), ("cd", "".into())]);
        assert_eq!(enc, b"\x03a=b\x03cd=");
    }
}
