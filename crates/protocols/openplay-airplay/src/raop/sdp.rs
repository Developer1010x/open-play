//! The SDP body of RAOP's ANNOUNCE.
//!
//! Format from [owntone] `raop_make_sdp` (`SDP_PLD_FMT` and
//! `SDP_PLD_FMT_NO_ENC`), which matches [nto] 5.1 "ANNOUNCE for Apple Lossless
//! audio from iTunes" and [libraop] `raopcl_connect`:
//!
//! ```text
//! v=0
//! o=iTunes <session id> 0 IN IP4 <sender address>
//! s=iTunes
//! c=IN IP4 <receiver address>
//! t=0 0
//! m=audio 0 RTP/AVP 96
//! a=rtpmap:96 AppleLossless
//! a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100
//! a=rsaaeskey:<base64>     (only when encrypting)
//! a=aesiv:<base64>         (only when encrypting)
//! ```
//!
//! `o=iTunes` and `s=iTunes` are what all three sources send; we keep them
//! because receivers are only known to work with them.
//!
//! The `fmtp` fields are the ALAC "magic cookie", `ALACSpecificConfig` in
//! [alac] `ALACAudioTypes.h`, in order: frame length 352, compatible version 0,
//! bit depth 16, rice history mult 40, rice initial history 10, rice limit 14,
//! channels 2, max run 255, max frame bytes 0, average bit rate 0, sample rate
//! 44100. Leaving the key attributes out when not encrypting matters: [owntone]
//! notes Apple TV 3 after update 6.0 fails otherwise.
//!
//! Base64 is written without `=` padding, as [nto] 5.5 says ("All binary data
//! are encoded using Base64 without padding") and [libraop] does
//! (`strremovechar(key, '=')`). [owntone] keeps the padding on `aesiv`; the
//! sources disagree there and we follow [nto].
//!
//! [nto]: super
//! [owntone]: super
//! [libraop]: super
//! [alac]: super

use std::net::IpAddr;

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;

use super::{FRAMES_PER_PACKET, SAMPLE_RATE};

/// Key material for an encrypted stream.
pub struct SdpKey<'a> {
    /// The AES key, already RSA-OAEP wrapped.
    pub wrapped_key: &'a [u8],
    pub iv: &'a [u8; 16],
}

fn addr_type(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(_) => "IP4",
        IpAddr::V6(_) => "IP6",
    }
}

/// Builds the ANNOUNCE body.
pub fn announce_sdp(session_id: u32, local: IpAddr, remote: IpAddr, key: Option<SdpKey>) -> String {
    let mut sdp = format!(
        "v=0\r\n\
         o=iTunes {session_id} 0 IN {} {local}\r\n\
         s=iTunes\r\n\
         c=IN {} {remote}\r\n\
         t=0 0\r\n\
         m=audio 0 RTP/AVP 96\r\n\
         a=rtpmap:96 AppleLossless\r\n\
         a=fmtp:96 {FRAMES_PER_PACKET} 0 16 40 10 14 2 255 0 0 {SAMPLE_RATE}\r\n",
        addr_type(local),
        addr_type(remote),
    );
    if let Some(key) = key {
        sdp += &format!(
            "a=rsaaeskey:{}\r\na=aesiv:{}\r\n",
            STANDARD_NO_PAD.encode(key.wrapped_key),
            STANDARD_NO_PAD.encode(key.iv)
        );
    }
    sdp
}

/// Encodes bytes the way RAOP headers and SDP want them: base64, no padding.
pub fn base64_no_pad(data: &[u8]) -> String {
    STANDARD_NO_PAD.encode(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_sdp_matches_owntone_format() {
        let sdp = announce_sdp(
            3413821438,
            "192.168.1.5".parse().unwrap(),
            "192.168.1.45".parse().unwrap(),
            None,
        );
        assert_eq!(
            sdp,
            "v=0\r\n\
             o=iTunes 3413821438 0 IN IP4 192.168.1.5\r\n\
             s=iTunes\r\n\
             c=IN IP4 192.168.1.45\r\n\
             t=0 0\r\n\
             m=audio 0 RTP/AVP 96\r\n\
             a=rtpmap:96 AppleLossless\r\n\
             a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n"
        );
        assert!(!sdp.contains("rsaaeskey"));
        assert!(!sdp.contains("aesiv"));
    }

    #[test]
    fn encrypted_sdp_has_unpadded_key_and_iv() {
        let wrapped = [0xffu8; 256];
        let iv = [0u8; 16];
        let sdp = announce_sdp(
            1,
            "fe80::1".parse().unwrap(),
            "fe80::2".parse().unwrap(),
            Some(SdpKey {
                wrapped_key: &wrapped,
                iv: &iv,
            }),
        );
        assert!(sdp.contains("o=iTunes 1 0 IN IP6 fe80::1\r\n"));
        assert!(sdp.contains("c=IN IP6 fe80::2\r\n"));
        // 16 zero bytes: 22 characters, no "==".
        assert!(sdp.ends_with("a=aesiv:AAAAAAAAAAAAAAAAAAAAAA\r\n"));
        let key_line = sdp.lines().find(|l| l.starts_with("a=rsaaeskey:")).unwrap();
        assert!(!key_line.ends_with('='));
        assert_eq!(key_line.len(), "a=rsaaeskey:".len() + 342); // ceil(256 * 4 / 3)
    }
}
