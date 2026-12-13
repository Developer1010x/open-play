//! What a receiver's `_raop._tcp` TXT record says about sending it audio.
//!
//! Keys, from [nto] 2.1 and [owntone] `raop_device_cb`:
//!
//! - `tp`: transports. Must include `UDP` (AirTunes v2); [owntone] discards a
//!   device without it.
//! - `pw`: password required (RTSP Digest, [nto] 7). We cannot send one yet.
//! - `sf`: status flags. [owntone] treats bit 9 (0x200) as "requires device
//!   verification" and runs its pairing for it. We do not pair for audio yet.
//! - `et`: encryption types. [nto]: 0 none, 1 RSA (AirPort Express), 3
//!   FairPlay, 4 MFiSAP, 5 FairPlay SAPv2.5.
//! - `ek`: [owntone] encrypts when `ek=1`.
//!
//! [nto]: super
//! [owntone]: super

use std::fmt;

/// How to protect the audio for this receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEncryption {
    /// Plain ALAC (`et` has 0).
    Clear,
    /// The RSA/AES scheme of `et=1`.
    Rsa,
}

/// Why we will not send audio to this receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// `tp` without `UDP`.
    NoUdp(String),
    /// `pw` is set.
    Password,
    /// `sf` bit 9.
    DeviceVerification,
    /// `et` lists only schemes we do not do (FairPlay, MFi-SAP).
    Encryption(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoUdp(tp) => write!(
                f,
                "the receiver only takes audio over {tp}; OpenPlay sends it over UDP"
            ),
            Refusal::Password => f.write_str(
                "the receiver asks for a password, which OpenPlay cannot send for audio yet",
            ),
            Refusal::DeviceVerification => f.write_str(
                "the receiver wants pairing (device verification) for audio, \
                 which OpenPlay does not do for audio yet",
            ),
            Refusal::Encryption(et) => write!(
                f,
                "the receiver only takes encrypted audio OpenPlay cannot make \
                 (et={et}: FairPlay or MFi authentication)"
            ),
        }
    }
}

fn get<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim())
}

fn parse_hex(s: &str) -> Option<u64> {
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u64::from_str_radix(s, 16).ok()
}

/// Decides, from the TXT record, whether and how to send audio.
///
/// Unencrypted is preferred whenever `et` allows it, unless `ek=1` asks for
/// encryption and RSA is on offer, which is what [owntone] does. With no `et`
/// key at all we send unencrypted: nothing says the receiver needs more, and
/// if it does, the ANNOUNCE fails with a status we explain.
///
/// [owntone]: super
pub fn choose_encryption(props: &[(String, String)]) -> Result<AudioEncryption, Refusal> {
    if let Some(tp) = get(props, "tp") {
        if !tp.to_ascii_uppercase().contains("UDP") {
            return Err(Refusal::NoUdp(tp.to_string()));
        }
    }
    if let Some(pw) = get(props, "pw") {
        if !pw.eq_ignore_ascii_case("false") && pw != "0" {
            return Err(Refusal::Password);
        }
    }
    if let Some(sf) = get(props, "sf").and_then(parse_hex) {
        if sf & (1 << 9) != 0 {
            return Err(Refusal::DeviceVerification);
        }
    }
    let Some(et) = get(props, "et") else {
        return Ok(AudioEncryption::Clear);
    };
    let types: Vec<&str> = et.split(',').map(str::trim).collect();
    let clear = types.contains(&"0");
    let rsa = types.contains(&"1");
    let wants_encryption = get(props, "ek") == Some("1");
    match (clear, rsa) {
        (_, true) if wants_encryption || !clear => Ok(AudioEncryption::Rsa),
        (true, _) => Ok(AudioEncryption::Clear),
        _ => Err(Refusal::Encryption(et.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txt(s: &[&str]) -> Vec<(String, String)> {
        s.iter()
            .map(|kv| {
                let (k, v) = kv.split_once('=').unwrap();
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    // TXT records below are copied from the device list in [owntone]
    // raop.c (comment above `raop_device_cb`) and [nto] 2.1.

    #[test]
    fn apple_tv_is_sent_clear() {
        let atv = txt(&[
            "tp=UDP",
            "sf=0x44",
            "et=0,3,5",
            "da=true",
            "cn=0,1,2,3",
            "am=AppleTV3,1",
        ]);
        assert_eq!(choose_encryption(&atv), Ok(AudioEncryption::Clear));
        let nto = txt(&["et=0,3,5", "pw=false", "sf=0x4", "tp=UDP"]);
        assert_eq!(choose_encryption(&nto), Ok(AudioEncryption::Clear));
    }

    #[test]
    fn xbmc_with_ek_gets_rsa() {
        let xbmc = txt(&["am=Xbmc,1", "pw=false", "tp=UDP", "et=0,1", "ek=1"]);
        assert_eq!(choose_encryption(&xbmc), Ok(AudioEncryption::Rsa));
    }

    #[test]
    fn rsa_only_gets_rsa() {
        assert_eq!(
            choose_encryption(&txt(&["et=1", "tp=UDP"])),
            Ok(AudioEncryption::Rsa)
        );
    }

    #[test]
    fn fairplay_only_is_refused() {
        let r = choose_encryption(&txt(&["et=3,5", "tp=UDP"])).unwrap_err();
        assert_eq!(r, Refusal::Encryption("3,5".into()));
        assert!(r.to_string().contains("FairPlay"));
        assert!(choose_encryption(&txt(&["et=4"])).is_err());
    }

    #[test]
    fn password_verification_and_tcp_are_refused() {
        assert_eq!(
            choose_encryption(&txt(&["pw=true", "et=0"])),
            Err(Refusal::Password)
        );
        assert_eq!(
            choose_encryption(&txt(&["sf=0x204", "et=0"])),
            Err(Refusal::DeviceVerification)
        );
        assert!(matches!(
            choose_encryption(&txt(&["tp=TCP", "et=0"])),
            Err(Refusal::NoUdp(_))
        ));
        // tp=TCP,UDP is fine.
        assert!(choose_encryption(&txt(&["tp=TCP,UDP", "et=0,1"])).is_ok());
    }

    #[test]
    fn no_et_means_clear() {
        assert_eq!(choose_encryption(&[]), Ok(AudioEncryption::Clear));
    }
}
