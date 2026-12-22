//! Port of `third_party/uxplay/lib/playfair/sap_hash.c` (PlayFair, GPL).

use super::garble::garble;
use super::tables::{SAP_BUFFER0, SAP_BUFFER2, SAP_BUFFER4, SAP_I0_INDEX};

/// `rol8`: an 8-bit rotate (`count` 1..=7 at every call site).
pub(crate) fn rol8(input: u8, count: u32) -> u8 {
    input.rotate_left(count)
}

/// `sap_hash`: 16 bytes out of a 64-byte block.
pub(crate) fn sap_hash(block_in: &[u8; 64]) -> [u8; 16] {
    let mut buffer0 = SAP_BUFFER0;
    let mut buffer1 = [0u8; 210];
    let mut buffer2 = SAP_BUFFER2;
    // Uninitialised in the C; garble writes every index sap_hash reads.
    let mut buffer3 = [0u8; 132];
    let mut buffer4 = SAP_BUFFER4;

    // The C reads little-endian words and takes their bytes high first.
    for (i, b) in buffer1.iter_mut().enumerate() {
        let w = (i % 64) >> 2;
        *b = block_in[4 * w + (3 - i % 4)];
    }
    // The C computes the indices as unsigned 32-bit values, so (i - 155)
    // wraps to 2^32 - ..., and 2^32 is not a multiple of 210.
    let at = |i: u32, d: u32| (i.wrapping_sub(d) % 210) as usize;
    for i in 0..840u32 {
        let x = buffer1[at(i, 155)];
        let y = buffer1[at(i, 57)];
        let z = buffer1[at(i, 13)];
        let w = buffer1[at(i, 0)];
        buffer1[(i % 210) as usize] = rol8(y, 5)
            .wrapping_add(rol8(z, 3) ^ w)
            .wrapping_sub(rol8(x, 7));
    }
    garble(
        &mut buffer0,
        &mut buffer1,
        &mut buffer2,
        &mut buffer3,
        &mut buffer4,
    );

    let mut key = [0xE1u8; 16];
    for i in 0..11 {
        if i == 3 {
            key[i] = 0x3d;
        } else {
            key[i] = key[i].wrapping_add(buffer3[SAP_I0_INDEX[i] * 4]);
        }
    }
    for (i, b) in buffer0.iter().enumerate() {
        key[i % 16] ^= b;
    }
    for (i, b) in buffer2.iter().enumerate() {
        key[i % 16] ^= b;
    }
    for (i, b) in buffer1.iter().enumerate() {
        key[i % 16] ^= b;
    }
    // 2^32 is a multiple of 16, so the wrap of (i - 7) and friends is mod 16.
    let at16 = |i: u32, d: u32| (i.wrapping_sub(d) % 16) as usize;
    for _ in 0..16 {
        for i in 0..16u32 {
            let x = key[at16(i, 7)];
            let y = key[i as usize];
            let z = key[at16(i, 37)];
            let w = key[at16(i, 177)];
            key[i as usize] = rol8(x, 1) ^ y ^ rol8(z, 6) ^ rol8(w, 5);
        }
    }
    key
}
