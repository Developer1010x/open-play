//! RAOP's RTP packets: audio, sync, and timing replies.
//!
//! Payload types, [nto] 5.2: 82 timing request, 83 timing reply, 84 sync, 85
//! retransmit request, 86 retransmit reply (all on the control or timing port
//! with the marker bit set, so they read 0xd2..0xd6), and 96 audio on the
//! server port.
//!
//! The RAOP timing packets are **not** NTP packets: they are an 8-byte
//! RTP-like header and three NTP timestamps, 32 bytes in all ([nto] 5.2,
//! [libraop] `rtp_time_pkt_t`). So `crate::ntp::NtpServer`, which answers
//! 48-byte NTP v4 packets for mirroring, does not fit, and this module has its
//! own reply builder.
//!
//! [nto]: super
//! [libraop]: super

use std::time::{SystemTime, UNIX_EPOCH};

/// RTP version 2, no padding, extension or CSRCs. [owntone] `rtp_packet_next`.
///
/// [owntone]: super
const RTP_V2: u8 = 0x80;
/// RTP extension bit. [nto]: set on the first sync packet after RECORD or FLUSH.
///
/// [nto]: super
const EXTENSION: u8 = 0x10;
/// RTP marker bit.
const MARKER: u8 = 0x80;

/// Payload type of audio. [nto] 5.2, [owntone] `RAOP_RTP_PAYLOADTYPE`.
///
/// [nto]: super
/// [owntone]: super
pub const PT_AUDIO: u8 = 0x60;
/// Payload type of a timing request from the receiver.
pub const PT_TIMING_REQUEST: u8 = 0x52;
/// Payload type of our timing reply.
pub const PT_TIMING_REPLY: u8 = 0x53;
/// Payload type of a sync packet.
pub const PT_SYNC: u8 = 0x54;
/// Payload type of a retransmit request from the receiver.
pub const PT_RETRANSMIT_REQUEST: u8 = 0x55;

/// Length of an audio packet's RTP header.
pub const AUDIO_HEADER_LEN: usize = 12;
/// Length of a sync packet.
pub const SYNC_LEN: usize = 20;
/// Length of a timing request or reply.
pub const TIMING_LEN: usize = 32;

/// Seconds from 1900-01-01 (NTP epoch) to 1970-01-01.
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// A 64-bit NTP timestamp: seconds since 1900 and a binary fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtpTime {
    pub seconds: u32,
    pub fraction: u32,
}

impl NtpTime {
    /// The wall clock now. The same clock goes into sync packets and timing
    /// replies, which is what lets the receiver relate the two.
    pub fn now() -> Self {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            seconds: (d.as_secs() + NTP_UNIX_OFFSET) as u32,
            fraction: ((u64::from(d.subsec_nanos()) << 32) / 1_000_000_000) as u32,
        }
    }

    /// Eight bytes: seconds, then fraction, both big-endian.
    pub fn to_bytes(self) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&self.seconds.to_be_bytes());
        out[4..].copy_from_slice(&self.fraction.to_be_bytes());
        out
    }

    /// Reads seconds, then fraction, both big-endian.
    pub fn from_bytes(b: &[u8; 8]) -> Self {
        Self {
            seconds: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            fraction: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        }
    }
}

/// One audio packet: 12-byte RTP header, then the (maybe encrypted) ALAC frame.
///
/// The marker bit is set on the first packet after RECORD or FLUSH ([nto] 5.2
/// "Audio packets", and [libraop] `0x60 | (first_pkt ? 0x80 : 0)`).
///
/// [nto]: super
/// [libraop]: super
pub fn audio_packet(first: bool, seq: u16, timestamp: u32, ssrc: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(AUDIO_HEADER_LEN + payload.len());
    p.push(RTP_V2);
    p.push(PT_AUDIO | if first { MARKER } else { 0 });
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&timestamp.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

/// A sync packet for the control port.
///
/// Layout, [libraop] `rtp_sync_pkt_t` and [owntone] `sync_packet_ntp_make`;
/// [nto] 5.2 gives the same 20 bytes:
///
/// | bytes | value |
/// |---|---|
/// | 0 | 0x80, or 0x90 (extension bit) for the first after RECORD/FLUSH |
/// | 1 | 0xd4: marker + payload type 84 |
/// | 2..4 | 0x0007 |
/// | 4..8 | RTP timestamp now playing: next timestamp minus latency |
/// | 8..16 | NTP time now |
/// | 16..20 | RTP timestamp of the next audio packet |
///
/// Bytes 2..4: [nto]'s capture shows `00 04` and calls it a sequence number;
/// [libraop] ("seems that seq=7 shall be forced") and [owntone] (iTunes'
/// value, which shairport-sync reads as "add 11025 frames latency") both send
/// `00 07`. We send `00 07`, as the two working senders do.
///
/// [nto]: super
/// [libraop]: super
/// [owntone]: super
pub fn sync_packet(first: bool, playing_now: u32, now: NtpTime, next: u32) -> [u8; SYNC_LEN] {
    let mut p = [0u8; SYNC_LEN];
    p[0] = RTP_V2 | if first { EXTENSION } else { 0 };
    p[1] = MARKER | PT_SYNC;
    p[2] = 0x00;
    p[3] = 0x07;
    p[4..8].copy_from_slice(&playing_now.to_be_bytes());
    p[8..16].copy_from_slice(&now.to_bytes());
    p[16..20].copy_from_slice(&next.to_be_bytes());
    p
}

/// The reply to a receiver's timing request, or `None` if `request` is not one.
///
/// Request and reply are 32 bytes: 8-byte header (marker + type 82 or 83;
/// bytes 4..8 unused), then origin, receive and transmit NTP timestamps. The
/// reply's origin is the request's transmit time ([nto] 5.2 example: the
/// reply's first timestamp equals the request's last; [libraop]
/// `rsp.ref_time = req.send_time`). We copy the request's header with the
/// payload type changed, as [libraop] does, and zero bytes 4..8 as [nto]'s
/// capture shows.
///
/// [nto]: super
/// [libraop]: super
pub fn timing_reply(request: &[u8], received: NtpTime, sent: NtpTime) -> Option<[u8; TIMING_LEN]> {
    if request.len() < TIMING_LEN || request[1] & 0x7f != PT_TIMING_REQUEST {
        return None;
    }
    let mut p = [0u8; TIMING_LEN];
    p[0] = request[0];
    p[1] = MARKER | PT_TIMING_REPLY;
    p[2..4].copy_from_slice(&request[2..4]);
    p[8..16].copy_from_slice(&request[24..32]);
    p[16..24].copy_from_slice(&received.to_bytes());
    p[24..32].copy_from_slice(&sent.to_bytes());
    Some(p)
}

/// The parts of an audio packet's header. For tests and logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioHeader {
    pub marker: bool,
    pub payload_type: u8,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

/// Reads the header of an audio packet.
pub fn parse_audio_header(p: &[u8]) -> Option<AudioHeader> {
    if p.len() < AUDIO_HEADER_LEN || p[0] != RTP_V2 {
        return None;
    }
    Some(AudioHeader {
        marker: p[1] & MARKER != 0,
        payload_type: p[1] & 0x7f,
        seq: u16::from_be_bytes([p[2], p[3]]),
        timestamp: u32::from_be_bytes([p[4], p[5], p[6], p[7]]),
        ssrc: u32::from_be_bytes([p[8], p[9], p[10], p[11]]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_header_layout() {
        let p = audio_packet(true, 0xb191, 0xf77916c2, 0xe8bb6b2c, &[0xbb, 0x5c]);
        // The first 12 bytes of [nto]'s captured audio packet, marker set.
        assert_eq!(
            p[..12],
            [0x80, 0xe0, 0xb1, 0x91, 0xf7, 0x79, 0x16, 0xc2, 0xe8, 0xbb, 0x6b, 0x2c]
        );
        assert_eq!(&p[12..], &[0xbb, 0x5c]);
        let h = parse_audio_header(&p).unwrap();
        assert!(h.marker);
        assert_eq!(h.payload_type, 0x60);
        assert_eq!(h.seq, 0xb191);
        let p = audio_packet(false, 1, 2, 3, &[]);
        assert_eq!(p[1], 0x60);
    }

    #[test]
    fn sync_layout() {
        let now = NtpTime {
            seconds: 0x83ab1c49,
            fraction: 0x2fe422e2,
        };
        let p = sync_packet(true, 0xc7cd11a8, now, 0xc7ce3f1f);
        assert_eq!(
            p,
            [
                0x90, 0xd4, 0x00, 0x07, 0xc7, 0xcd, 0x11, 0xa8, 0x83, 0xab, 0x1c, 0x49, 0x2f, 0xe4,
                0x22, 0xe2, 0xc7, 0xce, 0x3f, 0x1f
            ]
        );
        assert_eq!(sync_packet(false, 0, now, 0)[0], 0x80);
    }

    /// [nto]'s timing query and reply, byte for byte (only the times we
    /// generate differ).
    #[test]
    fn timing_reply_matches_capture() {
        let request = [
            0x80, 0xd2, 0x00, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0x83, 0xc1, 0x17, 0xcc, 0xaf, 0xba, 0x9b, 0x32,
        ];
        let recv = NtpTime::from_bytes(&[0x83, 0xc1, 0x17, 0xcc, 0xb0, 0x12, 0xce, 0xb6]);
        let sent = NtpTime::from_bytes(&[0x83, 0xc1, 0x17, 0xcc, 0xb0, 0x14, 0x10, 0x47]);
        let reply = timing_reply(&request, recv, sent).unwrap();
        assert_eq!(
            reply,
            [
                0x80, 0xd3, 0x00, 0x07, 0, 0, 0, 0, 0x83, 0xc1, 0x17, 0xcc, 0xaf, 0xba, 0x9b, 0x32,
                0x83, 0xc1, 0x17, 0xcc, 0xb0, 0x12, 0xce, 0xb6, 0x83, 0xc1, 0x17, 0xcc, 0xb0, 0x14,
                0x10, 0x47
            ]
        );
        assert!(timing_reply(&request[..31], recv, sent).is_none());
        let mut not_timing = request;
        not_timing[1] = 0xd5;
        assert!(timing_reply(&not_timing, recv, sent).is_none());
    }

    #[test]
    fn ntp_now_is_after_2020() {
        // 2020-01-01 is 3786825600 seconds after 1900-01-01.
        assert!(NtpTime::now().seconds > 3_786_825_600);
    }
}
