//! The screen-mirroring stream (`lib/raop_rtp_mirror.c` and
//! `lib/mirror_buffer.c`): a TCP stream of packets, each a 128-byte header and
//! a payload. Video payloads are AES-128-CTR encrypted, H.264 access units
//! with 4-byte length prefixes; codec packets carry the SPS and PPS in the
//! clear.
//!
//! This module is pure: the caller reads [`HEADER_LEN`] bytes, calls
//! [`Header::parse`], reads `payload_len` bytes, and hands both to
//! [`MirrorStream::packet`], which gives back Annex B access units ready for a
//! decoder.
//!
//! Where UxPlay trusts the sender (the SPS and PPS sizes, a zero-length NAL
//! unit, a payload shorter than the bytes it held back), this checks, and a
//! frame that does not parse is dropped rather than passed on marked bad.

use aes::Aes128;
use cipher::{KeyIvInit, StreamCipher};

use crate::pairing::sha512_16;

type Ctr = ctr::Ctr128BE<Aes128>;

/// Header length.
pub const HEADER_LEN: usize = 128;
/// The largest payload accepted. A 4K IDR frame is a few hundred kilobytes;
/// type 5 reports carry a 25,000-byte trailer. More than this ends the
/// stream rather than allocating what a sender asks for.
pub const MAX_PAYLOAD: usize = 8 * 1024 * 1024;

const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// One packet's header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub payload_len: usize,
    /// `packet[4]`: 0 video, 1 codec (SPS and PPS), 2 old heartbeat, 5 report.
    pub kind: u8,
    /// `packet[6]`: 0x56 or 0x5e on a codec packet means the sender paused.
    pub option: u8,
    /// NTP-format time the sender stamped (32.32; not since 1900).
    pub ntp_raw: u64,
    /// `packet[56..64]`: the picture size, on codec packets.
    pub width: f32,
    pub height: f32,
    /// `packet[40..48]`: the sender's screen size, on codec packets.
    pub source_width: f32,
    pub source_height: f32,
}

/// Why a mirror packet was refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MirrorError {
    #[error("payload of {0} bytes is over the limit")]
    TooLarge(usize),
    #[error("the sender switched codec, or sent one that was not offered")]
    Codec,
}

fn f32_at(h: &[u8; HEADER_LEN], at: usize) -> f32 {
    f32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]])
}

impl Header {
    /// Parse; refuses a payload over [`MAX_PAYLOAD`] (end the stream).
    pub fn parse(h: &[u8; HEADER_LEN]) -> Result<Self, MirrorError> {
        let payload_len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
        if payload_len > MAX_PAYLOAD {
            return Err(MirrorError::TooLarge(payload_len));
        }
        let mut ts = [0u8; 8];
        ts.copy_from_slice(&h[8..16]);
        Ok(Self {
            payload_len,
            kind: h[4],
            option: h[6],
            ntp_raw: u64::from_le_bytes(ts),
            width: f32_at(h, 56),
            height: f32_at(h, 60),
            source_width: f32_at(h, 40),
            source_height: f32_at(h, 44),
        })
    }

    /// The sender's time in nanoseconds
    /// (`raop_ntp_timestamp_to_nano_seconds(raw, false)`).
    pub fn ntp_nanos(&self) -> u64 {
        let seconds = self.ntp_raw >> 32;
        let fraction = self.ntp_raw & 0xffff_ffff;
        seconds * 1_000_000_000 + ((fraction * 1_000_000_000) >> 32)
    }
}

/// The video key stream: one AES-128-CTR stream over every encrypted payload
/// byte, in order (what `mirror_buffer_decrypt` amounts to).
pub struct MirrorCipher {
    ctr: Ctr,
}

impl MirrorCipher {
    /// `mirror_buffer_init_aes`: key and IV from the SETUP stream key and the
    /// stream's `streamConnectionID`.
    pub fn new(stream_key: &[u8; 16], stream_connection_id: u64) -> Self {
        let key = sha512_16(&[
            format!("AirPlayStreamKey{stream_connection_id}").as_bytes(),
            stream_key,
        ]);
        let iv = sha512_16(&[
            format!("AirPlayStreamIV{stream_connection_id}").as_bytes(),
            stream_key,
        ]);
        Self {
            ctr: Ctr::new(&key.into(), &iv.into()),
        }
    }

    pub fn decrypt(&mut self, buf: &mut [u8]) {
        self.ctr.apply_keystream(buf);
    }
}

/// What a packet gave.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// An Annex B access unit (SPS and PPS first, after a codec packet).
    Frame {
        data: Vec<u8>,
        ntp_raw: u64,
        /// Carries the SPS and PPS: a decoder can start here.
        keyframe: bool,
    },
    /// New SPS and PPS; the picture size the sender reports.
    Format {
        width: f32,
        height: f32,
    },
    /// The sender stopped sending (screen locked, app in the background).
    Paused,
    Resumed,
    /// An encrypted payload that did not parse (wrong key, or garbage):
    /// dropped. Many in a row mean the key is wrong.
    Dropped,
}

/// One mirroring connection's state.
pub struct MirrorStream {
    cipher: MirrorCipher,
    /// SPS and PPS waiting for the next frame, with their timestamp.
    parameter_sets: Option<(Vec<u8>, u64)>,
    paused: bool,
}

impl MirrorStream {
    pub fn new(cipher: MirrorCipher) -> Self {
        Self {
            cipher,
            parameter_sets: None,
            paused: false,
        }
    }

    /// Handle one packet. `payload` is decrypted in place. `Ok(vec![])` for
    /// packets with nothing to show (reports, heartbeats); `Err` ends the
    /// stream.
    pub fn packet(
        &mut self,
        header: &Header,
        payload: &mut [u8],
    ) -> Result<Vec<Event>, MirrorError> {
        match header.kind {
            0 => {
                // Always decrypt, even a frame we drop: the key stream runs
                // over every byte.
                self.cipher.decrypt(payload);
                let prefix = match self.parameter_sets.take() {
                    Some((ps, ts)) if ts == header.ntp_raw => Some(ps),
                    _ => None,
                };
                if !length_prefixed_to_annex_b(payload) {
                    return Ok(vec![Event::Dropped]);
                }
                let keyframe = prefix.is_some();
                let data = match prefix {
                    Some(mut ps) => {
                        ps.extend_from_slice(payload);
                        ps
                    }
                    None => payload.to_vec(),
                };
                Ok(vec![Event::Frame {
                    data,
                    ntp_raw: header.ntp_raw,
                    keyframe,
                }])
            }
            1 => {
                let mut events = Vec::new();
                let stopping = header.option == 0x56 || header.option == 0x5e;
                if stopping && !self.paused {
                    self.paused = true;
                    events.push(Event::Paused);
                } else if self.paused && (header.option == 0x16 || header.option == 0x1e) {
                    self.paused = false;
                    events.push(Event::Resumed);
                }
                // No payload: a codec other than H.264, which we never offer.
                // HEVC ("hvc1" at 4): likewise not offered.
                if payload.is_empty() || payload.get(4..8) == Some(b"hvc1") {
                    return Err(MirrorError::Codec);
                }
                match parameter_sets(payload) {
                    Some(ps) => {
                        self.parameter_sets = Some((ps, header.ntp_raw));
                        events.push(Event::Format {
                            width: header.width,
                            height: header.height,
                        });
                    }
                    None => {
                        // Malformed: keep no stale sets, show nothing until
                        // the next good codec packet.
                        self.parameter_sets = None;
                    }
                }
                Ok(events)
            }
            // 2: old heartbeat, 5: a performance report (a binary plist we
            // do not need), others: unknown. All ignored, as UxPlay does.
            _ => Ok(Vec::new()),
        }
    }
}

/// The SPS and PPS of an H.264 codec payload (an `avcC` record: SPS length at
/// 6, SPS at 8, PPS length at SPS length + 9, PPS after it), as Annex B.
pub fn parameter_sets(p: &[u8]) -> Option<Vec<u8>> {
    let sps_len = u16::from_be_bytes([*p.get(6)?, *p.get(7)?]) as usize;
    let sps = p.get(8..8 + sps_len)?;
    let at = sps_len + 9;
    let pps_len = u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]) as usize;
    let pps = p.get(at + 2..at + 2 + pps_len)?;
    if sps.is_empty() || pps.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(sps_len + pps_len + 8);
    out.extend_from_slice(&START_CODE);
    out.extend_from_slice(sps);
    out.extend_from_slice(&START_CODE);
    out.extend_from_slice(pps);
    Some(out)
}

/// Replace each 4-byte big-endian length with a start code, in place. False
/// (buffer partly rewritten; drop it) unless the lengths cover the buffer
/// exactly with non-empty units whose forbidden bit is clear.
pub fn length_prefixed_to_annex_b(buf: &mut [u8]) -> bool {
    let mut at = 0usize;
    if buf.is_empty() {
        return false;
    }
    while at < buf.len() {
        let Some(len) = buf.get(at..at + 4) else {
            return false;
        };
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let start = at + 4;
        if len == 0 || len > buf.len() - start {
            return false;
        }
        if buf[start] & 0x80 != 0 {
            return false;
        }
        buf[at..start].copy_from_slice(&START_CODE);
        at = start + len;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{Rng, RngCore, SeedableRng};

    /// UxPlay's `mirror_buffer_decrypt`, fed packets of random sizes, and
    /// ours give the same bytes.
    #[test]
    fn decrypt_matches_the_c() {
        let Some(c) = uxplay_ref::crypto() else {
            eprintln!("SKIPPED: UxPlay's mirror C is not built here");
            return;
        };
        let mut r = StdRng::seed_from_u64(40);
        for _ in 0..40 {
            let mut key = [0u8; 16];
            r.fill_bytes(&mut key);
            let id: u64 = r.gen();
            let mut cm = c.mirror(&key, id);
            let mut ours = MirrorCipher::new(&key, id);
            for _ in 0..50 {
                // At least 16 bytes: the C overruns on a payload shorter than
                // the bytes it held back from the one before.
                let len = if r.gen_bool(0.3) {
                    r.gen_range(16..48)
                } else {
                    r.gen_range(16..5000)
                };
                let mut p = vec![0u8; len];
                r.fill_bytes(&mut p);
                let want = cm.decrypt(&p);
                ours.decrypt(&mut p);
                assert_eq!(p, want);
            }
        }
    }

    fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
        let mut p = vec![1, 0x64, 0, 0x28, 0xff, 0xe1];
        p.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        p.extend_from_slice(sps);
        p.push(1);
        p.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        p.extend_from_slice(pps);
        p
    }

    fn header(kind: u8, option: u8, ts: u64, len: usize) -> Header {
        let mut h = [0u8; HEADER_LEN];
        h[..4].copy_from_slice(&(len as u32).to_le_bytes());
        h[4] = kind;
        h[6] = option;
        h[8..16].copy_from_slice(&ts.to_le_bytes());
        h[56..60].copy_from_slice(&1920f32.to_le_bytes());
        h[60..64].copy_from_slice(&1080f32.to_le_bytes());
        Header::parse(&h).unwrap()
    }

    /// The sender's side: encrypt length-prefixed NAL units with the same
    /// key stream.
    struct Sender(MirrorCipher);
    impl Sender {
        fn frame(&mut self, nals: &[&[u8]]) -> Vec<u8> {
            let mut p = Vec::new();
            for n in nals {
                p.extend_from_slice(&(n.len() as u32).to_be_bytes());
                p.extend_from_slice(n);
            }
            self.0.decrypt(&mut p);
            p
        }
    }

    #[test]
    fn a_stream_gives_annex_b_frames_with_parameter_sets_first() {
        let key = [7u8; 16];
        let mut tx = Sender(MirrorCipher::new(&key, 42));
        let mut rx = MirrorStream::new(MirrorCipher::new(&key, 42));
        let sps = [0x67, 0x64, 0, 0x28];
        let pps = [0x68, 0xee, 0x3c, 0x80];
        let mut codec = avcc(&sps, &pps);
        let ev = rx
            .packet(&header(1, 0x16, 100, codec.len()), &mut codec)
            .unwrap();
        assert_eq!(
            ev,
            vec![Event::Format {
                width: 1920.0,
                height: 1080.0
            }]
        );

        let mut idr = tx.frame(&[&[0x06, 1, 2], &[0x65, 9, 9, 9]]);
        let ev = rx.packet(&header(0, 0, 100, idr.len()), &mut idr).unwrap();
        let want = [
            &[0, 0, 0, 1][..],
            &sps,
            &[0, 0, 0, 1],
            &pps,
            &[0, 0, 0, 1, 0x06, 1, 2],
            &[0, 0, 0, 1, 0x65, 9, 9, 9],
        ]
        .concat();
        assert_eq!(
            ev,
            vec![Event::Frame {
                data: want,
                ntp_raw: 100,
                keyframe: true
            }]
        );

        let mut p = tx.frame(&[&[0x41, 5]]);
        let ev = rx.packet(&header(0, 0, 200, p.len()), &mut p).unwrap();
        assert_eq!(
            ev,
            vec![Event::Frame {
                data: vec![0, 0, 0, 1, 0x41, 5],
                ntp_raw: 200,
                keyframe: false
            }]
        );
    }

    #[test]
    fn parameter_sets_with_another_timestamp_are_not_prepended() {
        let key = [1u8; 16];
        let mut tx = Sender(MirrorCipher::new(&key, 1));
        let mut rx = MirrorStream::new(MirrorCipher::new(&key, 1));
        let mut codec = avcc(&[0x67, 1], &[0x68, 2]);
        rx.packet(&header(1, 0x16, 5, codec.len()), &mut codec)
            .unwrap();
        let mut p = tx.frame(&[&[0x65, 1]]);
        let ev = rx.packet(&header(0, 0, 6, p.len()), &mut p).unwrap();
        assert!(matches!(
            &ev[0],
            Event::Frame {
                keyframe: false,
                ..
            }
        ));
        // And they are gone, not kept for later.
        let mut p = tx.frame(&[&[0x41, 1]]);
        let ev = rx.packet(&header(0, 0, 5, p.len()), &mut p).unwrap();
        assert!(matches!(
            &ev[0],
            Event::Frame {
                keyframe: false,
                ..
            }
        ));
    }

    #[test]
    fn a_frame_that_does_not_parse_is_dropped_and_the_stream_goes_on() {
        let key = [2u8; 16];
        let mut tx = Sender(MirrorCipher::new(&key, 9));
        let mut rx = MirrorStream::new(MirrorCipher::new(&key, 9));
        let mut bad = tx.frame(&[&[0x41, 1, 2, 3]]);
        bad[3] ^= 0x10; // corrupt the length
        assert_eq!(
            rx.packet(&header(0, 0, 1, bad.len()), &mut bad).unwrap(),
            vec![Event::Dropped]
        );
        let mut good = tx.frame(&[&[0x41, 7]]);
        let ev = rx.packet(&header(0, 0, 2, good.len()), &mut good).unwrap();
        assert!(matches!(&ev[0], Event::Frame { .. }));
    }

    #[test]
    fn pause_and_resume() {
        let mut rx = MirrorStream::new(MirrorCipher::new(&[0; 16], 0));
        let mut c = avcc(&[0x67], &[0x68]);
        let ev = rx
            .packet(&header(1, 0x56, 1, c.len()), &mut c.clone())
            .unwrap();
        assert_eq!(ev[0], Event::Paused);
        let ev = rx
            .packet(&header(1, 0x56, 2, c.len()), &mut c.clone())
            .unwrap();
        assert!(!ev.contains(&Event::Paused));
        let ev = rx.packet(&header(1, 0x16, 3, c.len()), &mut c).unwrap();
        assert_eq!(ev[0], Event::Resumed);
    }

    #[test]
    fn other_codecs_end_the_stream() {
        let mut rx = MirrorStream::new(MirrorCipher::new(&[0; 16], 0));
        assert_eq!(
            rx.packet(&header(1, 0x16, 1, 0), &mut []),
            Err(MirrorError::Codec)
        );
        let mut hevc = b"\x01\x02\x03\x04hvc1....".to_vec();
        assert_eq!(
            rx.packet(&header(1, 0x1e, 1, hevc.len()), &mut hevc),
            Err(MirrorError::Codec)
        );
    }

    #[test]
    fn oversized_payloads_are_refused_in_the_header() {
        let mut h = [0u8; HEADER_LEN];
        h[..4].copy_from_slice(&((MAX_PAYLOAD + 1) as u32).to_le_bytes());
        assert_eq!(
            Header::parse(&h),
            Err(MirrorError::TooLarge(MAX_PAYLOAD + 1))
        );
        h[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Header::parse(&h).is_err());
    }

    #[test]
    fn ntp_nanos_is_the_c_formula() {
        let h = header(0, 0, (3u64 << 32) | 0x8000_0000, 0);
        assert_eq!(h.ntp_nanos(), 3_500_000_000);
        let h = header(0, 0, u64::MAX, 0);
        assert_eq!(h.ntp_nanos(), 0xffff_ffff * 1_000_000_000 + 999_999_999);
    }

    /// Random bytes into every parser: no panic, and nothing accepted that
    /// is not well formed.
    #[test]
    fn hostile_payloads_never_panic() {
        let mut r = StdRng::seed_from_u64(41);
        let mut rx = MirrorStream::new(MirrorCipher::new(&[3; 16], 3));
        for i in 0..20_000 {
            let len = if i % 3 == 0 {
                r.gen_range(0..16)
            } else {
                r.gen_range(0..600)
            };
            let mut p = vec![0u8; len];
            r.fill_bytes(&mut p);
            if i % 5 == 0 && len >= 8 {
                // Lengths that point near the end.
                let n = r.gen_range(0..len as u16 + 4);
                p[6..8].copy_from_slice(&n.to_be_bytes());
            }
            let _ = parameter_sets(&p);
            let mut q = p.clone();
            if length_prefixed_to_annex_b(&mut q) {
                // Re-walk: every unit non-empty and in bounds.
                let mut at = 0;
                while at < q.len() {
                    assert_eq!(&q[at..at + 4], &START_CODE);
                    let next = q[at + 4..]
                        .windows(4)
                        .position(|w| w == START_CODE)
                        .map(|x| x + at + 4);
                    at = next.unwrap_or(q.len());
                }
            }
            let kind = [0u8, 1, 2, 5, 9][r.gen_range(0..5)];
            let opt = [0u8, 0x16, 0x56, 0x1e, 0x5e][r.gen_range(0..5)];
            let _ = rx.packet(&header(kind, opt, r.gen(), p.len()), &mut p);
        }
    }

    #[test]
    fn empty_and_truncated_units_are_refused() {
        // A zero length at the end (the C reads one past the buffer here),
        // in the middle, a length one too long, and three stray bytes.
        for b in [
            &[0, 0, 0, 0][..],
            &[0, 0, 0, 0, 0, 0, 0, 1, 0x41],
            &[0, 0, 0, 2, 0x41],
            &[0, 0, 0, 1, 0x41, 0, 0, 0],
            &[0, 0, 0, 1, 0xc1],
        ] {
            assert!(!length_prefixed_to_annex_b(&mut b.to_vec()), "{b:?}");
        }
        let mut ok = vec![0, 0, 0, 1, 0x41, 0, 0, 0, 2, 0x01, 0xff];
        assert!(length_prefixed_to_annex_b(&mut ok));
        assert_eq!(ok, [0, 0, 0, 1, 0x41, 0, 0, 0, 1, 0x01, 0xff]);
    }

    #[test]
    fn parameter_sets_refuses_short_and_empty() {
        assert_eq!(parameter_sets(&[]), None);
        assert_eq!(parameter_sets(&avcc(&[], &[0x68])), None);
        assert_eq!(parameter_sets(&avcc(&[0x67], &[])), None);
        let mut p = avcc(&[0x67, 1, 2], &[0x68, 3]);
        p.pop();
        assert_eq!(parameter_sets(&p), None);
        assert_eq!(
            parameter_sets(&avcc(&[0x67, 1, 2], &[0x68, 3])),
            Some(vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3])
        );
    }
}
