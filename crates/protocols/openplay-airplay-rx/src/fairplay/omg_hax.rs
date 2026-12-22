//! Port of `third_party/uxplay/lib/playfair/omg_hax.c` and `playfair.c`
//! (PlayFair by EstebanKubata, GPL; UxPlay 1.73.7).
//!
//! Function for function, in the C's order. The C reads and writes 32-bit words
//! through `uint32_t *` casts of byte arrays, which on the little-endian
//! machines UxPlay runs on means little-endian words; this port says so with
//! `from_le_bytes` / `to_le_bytes`. `decrypt_sap`, `decrypt_key` and the
//! unused key schedule in `decryptMessage` are not ported: nothing calls them.

use super::md5::modified_md5;
use super::sap_hash::sap_hash;
use super::tables::*;

pub(crate) type KeySchedule = [[u32; 4]; 11];

fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]])
}

fn set_word(b: &mut [u8], i: usize, v: u32) {
    b[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
}

fn xor16(block: &mut [u8; 16], key: &[u8; 16]) {
    for (b, k) in block.iter_mut().zip(key) {
        *b ^= k;
    }
}

/// `z_xor` for one block.
pub(crate) fn z_xor(block: &mut [u8; 16]) {
    xor16(block, &Z_KEY);
}

/// `x_xor` for one block.
pub(crate) fn x_xor(block: &mut [u8; 16]) {
    xor16(block, &X_KEY);
}

/// `table_index`: one 256-byte row of `table_s1`.
fn table_index(i: usize) -> &'static [u8] {
    let start = ((31 * i) % 0x28) << 8;
    &TABLE_S1[start..start + 256]
}

/// `message_table_index`: one 256-byte row of `table_s2`.
fn message_table_index(i: usize) -> &'static [u8] {
    let start = ((97 * i) % 144) << 8;
    &TABLE_S2[start..start + 256]
}

/// `permute_table_2`: one 256-byte row of `table_s4`.
fn permute_table_2(i: usize) -> &'static [u8] {
    let start = ((71 * i) % 144) << 8;
    &TABLE_S4[start..start + 256]
}

/// The byte shuffle every permutation in the C shares: positions 0, 4, 8 and
/// 12 stay, the others move between rows (13<-9<-5<-1<-13, 2<->10, 6<->14,
/// 3<-7<-11<-15<-3). `f(position, value)` maps the byte that lands at
/// `position`.
fn shuffle(block: &mut [u8; 16], f: impl Fn(usize, u8) -> u8) {
    let b = *block;
    block[0] = f(0, b[0]);
    block[4] = f(4, b[4]);
    block[8] = f(8, b[8]);
    block[12] = f(12, b[12]);

    block[13] = f(13, b[9]);
    block[9] = f(9, b[5]);
    block[5] = f(5, b[1]);
    block[1] = f(1, b[13]);

    block[2] = f(2, b[10]);
    block[10] = f(10, b[2]);
    block[6] = f(6, b[14]);
    block[14] = f(14, b[6]);

    block[3] = f(3, b[7]);
    block[7] = f(7, b[11]);
    block[11] = f(11, b[15]);
    block[15] = f(15, b[3]);
}

/// `permute_block_1`: `table_s3`, row = position.
fn permute_block_1(block: &mut [u8; 16]) {
    // The C's offsets: 0x000 0x500 0xa00 0xf00 / 0x400 0x900 0xe00 0x300 /
    // 0x800 0xd00 0x200 0x700 / 0xc00 0x100 0x600 0xb00, by position.
    const ROW: [usize; 16] = [
        0x0, 0x5, 0xa, 0xf, 0x4, 0x9, 0xe, 0x3, 0x8, 0xd, 0x2, 0x7, 0xc, 0x1, 0x6, 0xb,
    ];
    shuffle(block, |pos, v| TABLE_S3[(ROW[pos] << 8) + v as usize]);
}

/// `permute_block_2`.
fn permute_block_2(block: &mut [u8; 16], round: usize) {
    shuffle(block, |pos, v| {
        permute_table_2(round * 16 + pos)[v as usize]
    });
}

/// `generate_key_schedule`.
pub(crate) fn generate_key_schedule(key_material: &[u8; 16]) -> KeySchedule {
    let mut ks = [[0xdeadbeef_u32; 4]; 11];
    // G: t_xor into the buffer that `key_data` aliases.
    let mut buffer = *key_material;
    xor16(&mut buffer, &T_KEY);
    let mut ti = 0;
    for (round, row) in ks.iter_mut().enumerate() {
        row[0] = word(&buffer, 0);
        let t1 = table_index(ti);
        let t2 = table_index(ti + 1);
        let t3 = table_index(ti + 2);
        let t4 = table_index(ti + 3);
        ti += 4;
        buffer[0] ^= t1[buffer[0x0d] as usize] ^ INDEX_MANGLE[round];
        buffer[1] ^= t2[buffer[0x0e] as usize];
        buffer[2] ^= t3[buffer[0x0f] as usize];
        buffer[3] ^= t4[buffer[0x0c] as usize];
        row[1] = word(&buffer, 1);
        let v = word(&buffer, 1) ^ word(&buffer, 0);
        set_word(&mut buffer, 1, v);
        row[2] = word(&buffer, 2);
        let v = word(&buffer, 2) ^ word(&buffer, 1);
        set_word(&mut buffer, 2, v);
        row[3] = word(&buffer, 3);
        let v = word(&buffer, 3) ^ word(&buffer, 2);
        set_word(&mut buffer, 3, v);
    }
    ks
}

/// `cycle`, in place.
pub(crate) fn cycle(block: &mut [u8; 16], ks: &KeySchedule) {
    for (i, k) in ks[10].iter().enumerate() {
        let v = word(block, i) ^ k;
        set_word(block, i, v);
    }
    permute_block_1(block);
    for round in 0..9 {
        let key0 = ks[9 - round][0].to_le_bytes();
        let ptr1 = TABLE_S5[(block[3] ^ key0[3]) as usize];
        let ptr2 = TABLE_S6[(block[2] ^ key0[2]) as usize];
        let ptr3 = TABLE_S8[(block[0] ^ key0[0]) as usize];
        let ptr4 = TABLE_S7[(block[1] ^ key0[1]) as usize];
        set_word(block, 0, ptr1 ^ ptr2 ^ ptr3 ^ ptr4);

        let key1 = ks[9 - round][1].to_le_bytes();
        let ptr2 = TABLE_S5[(block[7] ^ key1[3]) as usize];
        let ptr1 = TABLE_S6[(block[6] ^ key1[2]) as usize];
        let ptr4 = TABLE_S7[(block[5] ^ key1[1]) as usize];
        let ptr3 = TABLE_S8[(block[4] ^ key1[0]) as usize];
        let ab = ptr1 ^ ptr2 ^ ptr3 ^ ptr4;

        let key2 = ks[9 - round][2].to_le_bytes();
        let key3 = ks[9 - round][3].to_le_bytes();
        set_word(block, 1, ab);
        let w2 = TABLE_S5[(block[11] ^ key2[3]) as usize]
            ^ TABLE_S6[(block[10] ^ key2[2]) as usize]
            ^ TABLE_S7[(block[9] ^ key2[1]) as usize]
            ^ TABLE_S8[(block[8] ^ key2[0]) as usize];
        set_word(block, 2, w2);
        let w3 = TABLE_S5[(block[15] ^ key3[3]) as usize]
            ^ TABLE_S6[(block[14] ^ key3[2]) as usize]
            ^ TABLE_S7[(block[13] ^ key3[1]) as usize]
            ^ TABLE_S8[(block[12] ^ key3[0]) as usize];
        set_word(block, 3, w3);
        permute_block_2(block, 8 - round);
    }
    for (i, k) in ks[0].iter().enumerate() {
        let v = word(block, i) ^ k;
        set_word(block, i, v);
    }
}

/// `decryptMessage`. `None` for a mode above 3, where the C reads out of
/// bounds (`message_key[mode]`) and leaves its buffer uninitialised.
pub(crate) fn decrypt_message(message: &[u8; 164]) -> Option<[u8; 128]> {
    let mode = message[12] as usize;
    if mode > 3 {
        return None;
    }
    let mut out = [0u8; 128];
    for i in 0..8 {
        let mut buffer = [0u8; 16];
        let src = if mode == 3 {
            0x80 - 0x10 * i
        } else {
            0x10 * (i + 1)
        };
        buffer.copy_from_slice(&message[src..src + 16]);
        for j in 0..9 {
            let base = 0x80 - 0x10 * j;
            shuffle(&mut buffer, |pos, v| {
                message_table_index(base + pos)[v as usize] ^ MESSAGE_KEY[mode][base + pos]
            });
            let b = buffer;
            for w in 0..4 {
                let v = TABLE_S9[b[4 * w] as usize]
                    ^ TABLE_S9[0x100 + b[4 * w + 1] as usize]
                    ^ TABLE_S9[0x200 + b[4 * w + 2] as usize]
                    ^ TABLE_S9[0x300 + b[4 * w + 3] as usize];
                set_word(&mut buffer, w, v);
            }
        }
        shuffle(&mut buffer, |pos, v| TABLE_S10[(pos << 8) + v as usize]);
        let (dst, prev): (usize, &[u8]) = if mode == 3 {
            let dst = 0x70 - 0x10 * i;
            if i < 7 {
                (dst, &message[dst..dst + 16])
            } else {
                (dst, &MESSAGE_IV[mode])
            }
        } else {
            let dst = 0x10 * i;
            if i > 0 {
                (dst, &message[dst..dst + 16])
            } else {
                (dst, &MESSAGE_IV[mode])
            }
        };
        for k in 0..16 {
            out[dst + k] = buffer[k] ^ prev[k];
        }
    }
    Some(out)
}

/// `generate_session_key`.
pub(crate) fn generate_session_key(old_sap: &[u8; 276], message: &[u8; 164]) -> Option<[u8; 16]> {
    let decrypted = decrypt_message(message)?;
    let mut new_sap = [0u8; 320];
    new_sap[0x000..0x011].copy_from_slice(&STATIC_SOURCE_1);
    new_sap[0x011..0x091].copy_from_slice(&decrypted);
    new_sap[0x091..0x111].copy_from_slice(&old_sap[0x80..0x100]);
    new_sap[0x111..0x140].copy_from_slice(&STATIC_SOURCE_2);
    let mut session_key = INITIAL_SESSION_KEY;
    for round in 0..5 {
        let base: &[u8; 64] = new_sap[round * 64..round * 64 + 64]
            .try_into()
            .expect("64 bytes");
        let md5 = modified_md5(base, &session_key);
        session_key = sap_hash(base);
        for i in 0..4 {
            let v = word(&session_key, i).wrapping_add(word(&md5, i));
            set_word(&mut session_key, i, v);
        }
    }
    for i in 0..4 {
        session_key[4 * i..4 * i + 4].reverse();
    }
    for b in session_key.iter_mut() {
        *b ^= 121;
    }
    Some(session_key)
}

/// `playfair_decrypt`: the 16-byte AES key from the 72-byte `ekey` of SETUP
/// and the 164-byte second `fp-setup` message.
pub(crate) fn playfair_decrypt(message3: &[u8; 164], cipher_text: &[u8; 72]) -> Option<[u8; 16]> {
    let chunk1 = &cipher_text[16..32];
    let mut block_in: [u8; 16] = cipher_text[56..72].try_into().expect("16 bytes");
    let sap_key = generate_session_key(&DEFAULT_SAP, message3)?;
    let ks = generate_key_schedule(&sap_key);
    z_xor(&mut block_in);
    cycle(&mut block_in, &ks);
    let mut key = [0u8; 16];
    for i in 0..16 {
        key[i] = block_in[i] ^ chunk1[i];
    }
    x_xor(&mut key);
    z_xor(&mut key);
    Some(key)
}
