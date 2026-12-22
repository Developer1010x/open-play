//! Port of `third_party/uxplay/lib/playfair/modified_md5.c` (PlayFair, GPL).
//!
//! MD5's round structure with a twist: after round 31 the C swaps message
//! words chosen by the running state. Words are little-endian (the C's
//! `uint32_t *` casts); the message is read big-endian, as the C does.

use super::tables::{MD5_SHIFT, MD5_SINES};

/// `modified_md5`.
pub(crate) fn modified_md5(block_in: &[u8; 64], key_in: &[u8; 16]) -> [u8; 16] {
    let mut block = *block_in;
    let key = |i: usize| {
        u32::from_le_bytes([
            key_in[4 * i],
            key_in[4 * i + 1],
            key_in[4 * i + 2],
            key_in[4 * i + 3],
        ])
    };
    let (mut a, mut b, mut c, mut d) = (key(0), key(1), key(2), key(3));
    for i in 0..64 {
        let j = match i {
            0..=15 => i,
            16..=31 => (5 * i + 1) % 16,
            32..=47 => (3 * i + 5) % 16,
            _ => 7 * i % 16,
        };
        let input = u32::from_be_bytes([
            block[4 * j],
            block[4 * j + 1],
            block[4 * j + 2],
            block[4 * j + 3],
        ]);
        let mut z = a.wrapping_add(input).wrapping_add(MD5_SINES[i]);
        let f = match i {
            0..=15 => (b & c) | (!b & d),
            16..=31 => (b & d) | (c & !d),
            32..=47 => b ^ c ^ d,
            _ => c ^ (b | !d),
        };
        z = z.wrapping_add(f).rotate_left(MD5_SHIFT[i]);
        z = z.wrapping_add(b);
        let tmp = d;
        d = c;
        c = b;
        b = z;
        a = tmp;
        if i == 31 {
            swap_words(&mut block, (a & 15) as usize, (b & 15) as usize);
            swap_words(&mut block, (c & 15) as usize, (d & 15) as usize);
            swap_words(
                &mut block,
                ((a >> 4) & 15) as usize,
                ((b >> 4) & 15) as usize,
            );
            swap_words(
                &mut block,
                ((a >> 8) & 15) as usize,
                ((b >> 8) & 15) as usize,
            );
            swap_words(
                &mut block,
                ((a >> 12) & 15) as usize,
                ((b >> 12) & 15) as usize,
            );
        }
    }
    let mut out = [0u8; 16];
    for (i, v) in [a, b, c, d].into_iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&key(i).wrapping_add(v).to_le_bytes());
    }
    out
}

/// `swap(&block_words[x], &block_words[y])`.
fn swap_words(block: &mut [u8; 64], x: usize, y: usize) {
    for k in 0..4 {
        block.swap(4 * x + k, 4 * y + k);
    }
}
