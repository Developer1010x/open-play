//! Uncompressed ("escape") ALAC frames for RAOP.
//!
//! RAOP receivers expect ALAC, 352 frames a packet. GStreamer's `avenc_alac`
//! cannot give that: with `frame-size=352` it still puts 4096 frames in every
//! buffer (its `codec_data` says frame length 0x1000; checked with gst-libav
//! 1.28). So, as [owntone] (`alac_encode_uncompressed`) and [libraop] do, we
//! wrap the raw PCM in an ALAC frame that says "not compressed". It costs about
//! 1.4 Mbit/s, which a LAN carries easily, and needs no encoder.
//!
//! Bit layout, big-endian bit order, for one stereo frame. The field order is
//! [alac] `ALACEncoder::Encode` (element tag) then `EncodeStereoEscape`;
//! [owntone] writes the same 23 header bits:
//!
//! | bits | value | meaning |
//! |---|---|---|
//! | 3 | 1 | element id `ID_CPE` (channel pair) |
//! | 4 | 0 | element instance tag |
//! | 12 | 0 | unused header |
//! | 1 | 0/1 | partial frame: a 32-bit frame count follows |
//! | 2 | 0 | bytes shifted |
//! | 1 | 1 | escape flag: samples are not compressed |
//! | (32) | n | frame count, only if partial |
//! | 16 × 2 × n | | samples, left then right, big-endian |
//! | 3 | 7 | `ID_END` |
//!
//! [owntone]: super
//! [libraop]: super
//! [alac]: super

use super::{BYTES_PER_FRAME, FRAMES_PER_PACKET};

/// [alac] `ALACBitUtilities.h`: `ID_CPE = 1`.
///
/// [alac]: super
const ID_CPE: u32 = 1;
/// [alac] `ALACBitUtilities.h`: `ID_END = 7`.
///
/// [alac]: super
const ID_END: u32 = 7;

/// Writes bits most significant first.
struct BitWriter {
    buf: Vec<u8>,
    /// Bits already used in the last byte, 0 when a new byte is needed.
    used: u32,
}

impl BitWriter {
    fn with_capacity(bytes: usize) -> Self {
        Self {
            buf: Vec::with_capacity(bytes),
            used: 0,
        }
    }

    fn write(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            if self.used == 0 {
                self.buf.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            if let Some(last) = self.buf.last_mut() {
                *last |= bit << (7 - self.used);
            }
            self.used = (self.used + 1) % 8;
        }
    }

    fn finish(self) -> Vec<u8> {
        self.buf
    }
}

/// Wraps interleaved S16LE stereo PCM in one uncompressed ALAC frame.
///
/// `pcm` must hold whole frames (a multiple of 4 bytes); a trailing partial
/// frame is dropped. A full packet is [`FRAMES_PER_PACKET`] frames and gives
/// 1412 bytes, the same as [owntone]'s `ALAC_HEADER_LEN + BODY_LEN + 1`. Any
/// other count sets the partial-frame flag and writes the count, as [alac] does.
///
/// [owntone]: super
/// [alac]: super
pub fn encode_uncompressed(pcm: &[u8]) -> Vec<u8> {
    let frames = pcm.len() / BYTES_PER_FRAME;
    let partial = frames != FRAMES_PER_PACKET as usize;
    let mut w = BitWriter::with_capacity(frames * BYTES_PER_FRAME + 8);

    w.write(ID_CPE, 3);
    w.write(0, 4); // element instance tag
    w.write(0, 12); // unused
    w.write(u32::from(partial), 1);
    w.write(0, 2); // bytes shifted
    w.write(1, 1); // escape: not compressed
    if partial {
        w.write(frames as u32, 32);
    }
    let (frames_chunks, _rest) = pcm.as_chunks::<BYTES_PER_FRAME>();
    for frame in frames_chunks {
        // Little-endian in, big-endian bits out.
        w.write(u32::from(u16::from_le_bytes([frame[0], frame[1]])), 16);
        w.write(u32::from(u16::from_le_bytes([frame[2], frame[3]])), 16);
    }
    w.write(ID_END, 3);
    w.finish()
}

#[cfg(test)]
pub(crate) mod test_support {
    /// Reads an uncompressed ALAC frame back to S16LE PCM, checking every
    /// header field. Written from the field table above, separately from the
    /// encoder, so the two do not share a mistake by construction.
    pub fn decode_uncompressed(data: &[u8]) -> Result<Vec<u8>, String> {
        let mut pos = 0usize;
        let mut read = |bits: u32| -> Result<u32, String> {
            let mut v = 0u32;
            for _ in 0..bits {
                let byte = *data.get(pos / 8).ok_or("ran out of bits")?;
                v = (v << 1) | u32::from((byte >> (7 - pos % 8)) & 1);
                pos += 1;
            }
            Ok(v)
        };
        if read(3)? != 1 {
            return Err("element is not ID_CPE".into());
        }
        if read(4)? != 0 || read(12)? != 0 {
            return Err("instance tag or unused bits not zero".into());
        }
        let partial = read(1)? == 1;
        if read(2)? != 0 {
            return Err("bytes shifted not zero".into());
        }
        if read(1)? != 1 {
            return Err("escape flag not set".into());
        }
        let frames = if partial {
            read(32)? as usize
        } else {
            super::FRAMES_PER_PACKET as usize
        };
        let mut pcm = Vec::with_capacity(frames * 4);
        for _ in 0..frames * 2 {
            pcm.extend_from_slice(&(read(16)? as u16).to_le_bytes());
        }
        if read(3)? != 7 {
            return Err("no ID_END".into());
        }
        Ok(pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::decode_uncompressed;
    use super::*;
    use crate::raop::PCM_BYTES_PER_PACKET;

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + 3) as u8).collect()
    }

    #[test]
    fn full_packet_is_1412_bytes_and_round_trips() {
        let pcm = pattern(PCM_BYTES_PER_PACKET);
        let alac = encode_uncompressed(&pcm);
        // 23 header bits + 352 * 32 sample bits + 3 end bits = 11290 bits.
        assert_eq!(alac.len(), 1412);
        assert_eq!(decode_uncompressed(&alac).unwrap(), pcm);
    }

    #[test]
    fn header_bits_are_exact() {
        let alac = encode_uncompressed(&[0u8; PCM_BYTES_PER_PACKET]);
        // 001 0000 000000000000 0 00 1 -> 0x20 0x00 0x02, then sample bits.
        assert_eq!(&alac[..3], &[0x20, 0x00, 0x02]);
        // 11290 bits = 1411 bytes + 2 bits. ID_END (111) is bits 11287..=11289:
        // the last bit of byte 1410 and the first two of byte 1411.
        assert_eq!(alac[1410] & 1, 1);
        assert_eq!(alac[1411], 0b1100_0000);
    }

    #[test]
    fn samples_are_big_endian_left_then_right() {
        let mut pcm = vec![0u8; PCM_BYTES_PER_PACKET];
        pcm[..4].copy_from_slice(&[0x34, 0x12, 0x78, 0x56]); // L=0x1234, R=0x5678
        let alac = encode_uncompressed(&pcm);
        // Samples start at bit 23, which is bit 7 of byte 2.
        let bits = u64::from_be_bytes(alac[2..10].try_into().unwrap());
        let first_32 = ((bits >> (64 - 7 - 32)) & 0xFFFF_FFFF) as u32;
        assert_eq!(first_32, 0x1234_5678);
    }

    #[test]
    fn partial_frame_carries_its_count() {
        let pcm = pattern(100 * 4);
        let alac = encode_uncompressed(&pcm);
        assert_eq!(decode_uncompressed(&alac).unwrap(), pcm);
    }
}
