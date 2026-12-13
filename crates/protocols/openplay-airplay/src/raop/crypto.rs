//! RAOP audio encryption: the "RSA" scheme of the AirPort Express (`et=1`).
//!
//! The sender makes a random AES-128 key and IV, wraps the key with Apple's
//! published RSA **public** key using RSAES-OAEP (SHA-1, MGF1-SHA-1, empty
//! label), and puts both in the ANNOUNCE SDP as `rsaaeskey` and `aesiv`. Each
//! audio payload is then AES-128-CBC encrypted, starting from the same IV for
//! every packet, over its whole 16-byte blocks only; the tail of fewer than 16
//! bytes is sent in the clear. Sources: [nto] 5.5 for the scheme, [owntone]
//! `raop_crypt_add_oaep_padding` (SHA-1 OAEP) and `packet_encrypt` (IV reset,
//! whole blocks), [libraop] `rsa_encrypt` (`RSA_PKCS1_OAEP_PADDING`) and
//! `raopcl_encrypt` (CBC by hand, IV per packet, the tail left clear).
//!
//! Only the public key exists here. The matching private key is not included,
//! derived or needed: sending only wraps, it never unwraps. Tests that unwrap
//! use a published test key pair (RFC 8017 / RSA Labs `oaep-vect.txt`), never
//! Apple's.
//!
//! [nto]: super
//! [owntone]: super
//! [libraop]: super

use aes::Aes128;
use cipher::generic_array::GenericArray;
use cipher::{BlockEncrypt, KeyInit};
use num_bigint::BigUint;
use rand::RngCore;
use sha1::{Digest, Sha1};

use crate::AirPlayError;

/// Apple's RAOP RSA public modulus, 2048 bits, big-endian.
///
/// Taken from [owntone] `src/outputs/raop.c` (`raop_rsa_pubkey`, raw bytes)
/// and checked byte for byte against [libraop] `src/raop_client.c`
/// (`rsa_encrypt`, base64 `59dE8qLieItsH1Wg...hEew==`): the two independent
/// copies decode to the same 256 bytes. The exponent is 65537 in both
/// (`raop_rsa_exp` = `01 00 01`, `e = "AQAB"`).
///
/// SHA-256 of these 256 bytes:
/// `bcab8f192eb454017f0cad661cb3da4b58ead76d09737eb8ad9dcd9a565791d0`,
/// pinned by `apple_modulus_fingerprint_is_pinned` below and recorded in
/// `docs/crypto.md`.
///
/// [owntone]: super
/// [libraop]: super
pub const APPLE_RAOP_RSA_MODULUS: [u8; 256] = [
    0xe7, 0xd7, 0x44, 0xf2, 0xa2, 0xe2, 0x78, 0x8b, 0x6c, 0x1f, 0x55, 0xa0, //
    0x8e, 0xb7, 0x05, 0x44, 0xa8, 0xfa, 0x79, 0x45, 0xaa, 0x8b, 0xe6, 0xc6, //
    0x2c, 0xe5, 0xf5, 0x1c, 0xbd, 0xd4, 0xdc, 0x68, 0x42, 0xfe, 0x3d, 0x10, //
    0x83, 0xdd, 0x2e, 0xde, 0xc1, 0xbf, 0xd4, 0x25, 0x2d, 0xc0, 0x2e, 0x6f, //
    0x39, 0x8b, 0xdf, 0x0e, 0x61, 0x48, 0xea, 0x84, 0x85, 0x5e, 0x2e, 0x44, //
    0x2d, 0xa6, 0xd6, 0x26, 0x64, 0xf6, 0x74, 0xa1, 0xf3, 0x04, 0x92, 0x9a, //
    0xde, 0x4f, 0x68, 0x93, 0xef, 0x2d, 0xf6, 0xe7, 0x11, 0xa8, 0xc7, 0x7a, //
    0x0d, 0x91, 0xc9, 0xd9, 0x80, 0x82, 0x2e, 0x50, 0xd1, 0x29, 0x22, 0xaf, //
    0xea, 0x40, 0xea, 0x9f, 0x0e, 0x14, 0xc0, 0xf7, 0x69, 0x38, 0xc5, 0xf3, //
    0x88, 0x2f, 0xc0, 0x32, 0x3d, 0xd9, 0xfe, 0x55, 0x15, 0x5f, 0x51, 0xbb, //
    0x59, 0x21, 0xc2, 0x01, 0x62, 0x9f, 0xd7, 0x33, 0x52, 0xd5, 0xe2, 0xef, //
    0xaa, 0xbf, 0x9b, 0xa0, 0x48, 0xd7, 0xb8, 0x13, 0xa2, 0xb6, 0x76, 0x7f, //
    0x6c, 0x3c, 0xcf, 0x1e, 0xb4, 0xce, 0x67, 0x3d, 0x03, 0x7b, 0x0d, 0x2e, //
    0xa3, 0x0c, 0x5f, 0xff, 0xeb, 0x06, 0xf8, 0xd0, 0x8a, 0xdd, 0xe4, 0x09, //
    0x57, 0x1a, 0x9c, 0x68, 0x9f, 0xef, 0x10, 0x72, 0x88, 0x55, 0xdd, 0x8c, //
    0xfb, 0x9a, 0x8b, 0xef, 0x5c, 0x89, 0x43, 0xef, 0x3b, 0x5f, 0xaa, 0x15, //
    0xdd, 0xe6, 0x98, 0xbe, 0xdd, 0xf3, 0x59, 0x96, 0x03, 0xeb, 0x3e, 0x6f, //
    0x61, 0x37, 0x2b, 0xb6, 0x28, 0xf6, 0x55, 0x9f, 0x59, 0x9a, 0x78, 0xbf, //
    0x50, 0x06, 0x87, 0xaa, 0x7f, 0x49, 0x76, 0xc0, 0x56, 0x2d, 0x41, 0x29, //
    0x56, 0xf8, 0x98, 0x9e, 0x18, 0xa6, 0x35, 0x5b, 0xd8, 0x15, 0x97, 0x82, //
    0x5e, 0x0f, 0xc8, 0x75, 0x34, 0x3e, 0xc7, 0x82, 0x11, 0x76, 0x25, 0xcd, //
    0xbf, 0x98, 0x44, 0x7b,
];

/// Apple's RAOP RSA public exponent. See [`APPLE_RAOP_RSA_MODULUS`].
pub const APPLE_RAOP_RSA_EXPONENT: u32 = 65_537;

/// Length of a SHA-1 digest, `hLen` in RFC 8017.
const SHA1_LEN: usize = 20;

/// An RSA public key, enough to wrap a key with OAEP.
#[derive(Clone)]
pub struct RsaPublicKey {
    n: BigUint,
    e: BigUint,
    /// Modulus length in bytes, `k` in RFC 8017.
    k: usize,
}

impl std::fmt::Debug for RsaPublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RsaPublicKey({} bits)", self.n.bits())
    }
}

impl RsaPublicKey {
    /// Apple's RAOP public key, for real receivers.
    pub fn apple_raop() -> Self {
        Self::from_be_bytes(
            &APPLE_RAOP_RSA_MODULUS,
            &APPLE_RAOP_RSA_EXPONENT.to_be_bytes(),
        )
    }

    /// A key from its big-endian modulus and exponent.
    pub fn from_be_bytes(modulus: &[u8], exponent: &[u8]) -> Self {
        let n = BigUint::from_bytes_be(modulus);
        let k = n.bits().div_ceil(8) as usize;
        Self {
            n,
            e: BigUint::from_bytes_be(exponent),
            k,
        }
    }

    /// RSAES-OAEP with SHA-1 and an empty label, with a fresh random seed.
    pub fn encrypt_oaep_sha1(&self, message: &[u8]) -> Result<Vec<u8>, AirPlayError> {
        let mut seed = [0u8; SHA1_LEN];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        self.encrypt_oaep_sha1_with_seed(message, &seed)
    }

    /// RFC 8017 section 7.1.1, step by step, with the seed given. Only tests
    /// give the seed; real use goes through [`Self::encrypt_oaep_sha1`].
    ///
    /// The output is always `k` bytes (I2OSP pads with leading zeros), as RFC
    /// 8017 says. [owntone] prints the integer with `GCRYMPI_FMT_USG`, which
    /// drops leading zero bytes, so in 1 of 256 cases its output is one byte
    /// shorter. We follow the RFC.
    ///
    /// [owntone]: super
    pub(crate) fn encrypt_oaep_sha1_with_seed(
        &self,
        message: &[u8],
        seed: &[u8; SHA1_LEN],
    ) -> Result<Vec<u8>, AirPlayError> {
        let k = self.k;
        // Step 1b: mLen <= k - 2hLen - 2.
        if k < 2 * SHA1_LEN + 2 || message.len() > k - 2 * SHA1_LEN - 2 {
            return Err(AirPlayError::Raop("OAEP: message too long for key".into()));
        }
        // Step 2a: lHash = Hash(L), L empty.
        let l_hash = Sha1::digest([]);
        // Steps 2b, 2c: DB = lHash || PS || 0x01 || M, length k - hLen - 1.
        let db_len = k - SHA1_LEN - 1;
        let mut db = vec![0u8; db_len];
        db[..SHA1_LEN].copy_from_slice(&l_hash);
        db[db_len - message.len() - 1] = 0x01;
        db[db_len - message.len()..].copy_from_slice(message);
        // Steps 2e, 2f: maskedDB = DB xor MGF(seed, k - hLen - 1).
        for (b, m) in db.iter_mut().zip(mgf1_sha1(seed, db_len)) {
            *b ^= m;
        }
        // Steps 2g, 2h: maskedSeed = seed xor MGF(maskedDB, hLen).
        let mut masked_seed = *seed;
        for (b, m) in masked_seed.iter_mut().zip(mgf1_sha1(&db, SHA1_LEN)) {
            *b ^= m;
        }
        // Step 2i: EM = 0x00 || maskedSeed || maskedDB.
        let mut em = Vec::with_capacity(k);
        em.push(0);
        em.extend_from_slice(&masked_seed);
        em.extend_from_slice(&db);
        // Steps 3, 4: c = m^e mod n, then I2OSP to k bytes.
        let c = BigUint::from_bytes_be(&em).modpow(&self.e, &self.n);
        let c = c.to_bytes_be();
        let mut out = vec![0u8; k - c.len()];
        out.extend_from_slice(&c);
        Ok(out)
    }
}

/// MGF1 with SHA-1, RFC 8017 appendix B.2.1.
pub(crate) fn mgf1_sha1(seed: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + SHA1_LEN);
    let mut counter: u32 = 0;
    while out.len() < len {
        let mut h = Sha1::new();
        h.update(seed);
        h.update(counter.to_be_bytes());
        out.extend_from_slice(&h.finalize());
        counter += 1;
    }
    out.truncate(len);
    out
}

/// The AES-128 key and IV for one audio session.
///
/// `Debug` does not print them.
#[derive(Clone)]
pub struct AudioKey {
    key: [u8; 16],
    iv: [u8; 16],
}

impl std::fmt::Debug for AudioKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AudioKey(..)")
    }
}

impl AudioKey {
    /// A fresh random key and IV from the operating system's generator.
    pub fn generate() -> Self {
        let mut key = [0u8; 16];
        let mut iv = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut key);
        rand::rngs::OsRng.fill_bytes(&mut iv);
        Self { key, iv }
    }

    /// A key and IV given by the caller. For tests.
    pub fn from_parts(key: [u8; 16], iv: [u8; 16]) -> Self {
        Self { key, iv }
    }

    /// The AES key, to be wrapped for the SDP.
    pub fn key(&self) -> &[u8; 16] {
        &self.key
    }

    /// The IV, sent in the clear as `aesiv`.
    pub fn iv(&self) -> &[u8; 16] {
        &self.iv
    }

    /// Encrypts one RTP payload in place: AES-128-CBC from the session IV over
    /// the whole 16-byte blocks, the remainder left as it is.
    pub fn encrypt_payload(&self, payload: &mut [u8]) {
        let cipher = Aes128::new(GenericArray::from_slice(&self.key));
        let mut chain = self.iv;
        let (blocks, _rest) = payload.as_chunks_mut::<16>();
        for block in blocks {
            for (b, c) in block.iter_mut().zip(chain) {
                *b ^= c;
            }
            let slice = block.as_mut_slice();
            cipher.encrypt_block(GenericArray::from_mut_slice(slice));
            chain.copy_from_slice(slice);
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Unwrapping, for tests only: the fake receiver in `tests.rs` uses these
    //! with a published *test* key pair. Nothing here touches Apple's key.

    use super::*;
    use cipher::BlockDecrypt;

    /// RFC 8017 / RSA Labs `oaep-vect.txt`, "Example 1": a 1024-bit test key.
    /// Copied from the Go standard library's `crypto/rsa/rsa_test.go`
    /// (`testEncryptOAEPData`, Key 1, Example 1.1).
    pub const TEST_N: &str = "a8b3b284af8eb50b387034a860f146c4919f318763cd6c5598c8ae4811a1e0abc4c7e0b082d693a5e7fced675cf4668512772c0cbc64a742c6c630f533c8cc72f62ae833c40bf25842e984bb78bdbf97c0107d55bdb662f5c4e0fab9845cb5148ef7392dd3aaff93ae1e6b667bb3d4247616d4f5ba10d4cfd226de88d39f16fb";
    pub const TEST_D: &str = "53339cfdb79fc8466a655c7316aca85c55fd8f6dd898fdaf119517ef4f52e8fd8e258df93fee180fa0e4ab29693cd83b152a553d4ac4d1812b8b9fa5af0e7f55fe7304df41570926f3311f15c4d65a732c483116ee3d3d2d0af3549ad9bf7cbfb78ad884f84d5beb04724dc7369b31def37d0cf539e9cfcdd3de653729ead5d1";

    pub fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    pub fn test_public_key() -> RsaPublicKey {
        RsaPublicKey::from_be_bytes(&hex(TEST_N), &65_537u32.to_be_bytes())
    }

    /// RSAES-OAEP-DECRYPT (RFC 8017 7.1.2) with the test private key.
    pub fn decrypt_oaep_sha1_test_key(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let n = BigUint::from_bytes_be(&hex(TEST_N));
        let d = BigUint::from_bytes_be(&hex(TEST_D));
        let k = n.bits().div_ceil(8) as usize;
        if ciphertext.len() != k {
            return Err(format!(
                "ciphertext is {} bytes, want {k}",
                ciphertext.len()
            ));
        }
        let m = BigUint::from_bytes_be(ciphertext)
            .modpow(&d, &n)
            .to_bytes_be();
        let mut em = vec![0u8; k - m.len()];
        em.extend_from_slice(&m);
        if em[0] != 0 {
            return Err("EM does not start with 0".into());
        }
        let (masked_seed, masked_db) = em[1..].split_at(SHA1_LEN);
        let mut seed = masked_seed.to_vec();
        for (b, m) in seed.iter_mut().zip(mgf1_sha1(masked_db, SHA1_LEN)) {
            *b ^= m;
        }
        let mut db = masked_db.to_vec();
        let db_mask = mgf1_sha1(&seed, db.len());
        for (b, m) in db.iter_mut().zip(db_mask) {
            *b ^= m;
        }
        if db[..SHA1_LEN] != Sha1::digest([])[..] {
            return Err("lHash mismatch".into());
        }
        let rest = &db[SHA1_LEN..];
        let one = rest
            .iter()
            .position(|&b| b != 0)
            .ok_or("no 0x01 separator")?;
        if rest[one] != 1 {
            return Err("bad separator".into());
        }
        Ok(rest[one + 1..].to_vec())
    }

    /// Undoes [`AudioKey::encrypt_payload`].
    pub fn decrypt_payload(key: &[u8; 16], iv: &[u8; 16], payload: &mut [u8]) {
        let cipher = Aes128::new(GenericArray::from_slice(key));
        let mut chain = *iv;
        let (blocks, _rest) = payload.as_chunks_mut::<16>();
        for block in blocks {
            let saved: [u8; 16] = *block;
            let slice = block.as_mut_slice();
            cipher.decrypt_block(GenericArray::from_mut_slice(slice));
            for (b, c) in slice.iter_mut().zip(chain) {
                *b ^= c;
            }
            chain = saved;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use sha2::Sha256;

    #[test]
    fn apple_modulus_fingerprint_is_pinned() {
        let digest = Sha256::digest(APPLE_RAOP_RSA_MODULUS);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "bcab8f192eb454017f0cad661cb3da4b58ead76d09737eb8ad9dcd9a565791d0"
        );
        let key = RsaPublicKey::apple_raop();
        assert_eq!(key.k, 256);
        assert_eq!(key.n.bits(), 2048);
        assert_eq!(key.e, BigUint::from(65_537u32));
    }

    /// Known answer from RFC 8017's test vectors (`oaep-vect.txt` Example 1.1,
    /// via Go's `crypto/rsa` tests): fixed seed in, exact ciphertext out. A
    /// round trip alone would pass with a padding mistake made the same way
    /// on both sides; this cannot.
    #[test]
    fn oaep_matches_rfc_vector_1_1() {
        let message = hex("6628194e12073db03ba94cda9ef9532397d50dba79b987004afefe34");
        let seed: [u8; 20] = hex("18b776ea21069d69776a33e96bad48e1dda0a5ef")
            .try_into()
            .unwrap();
        let expected = hex(
            "354fe67b4a126d5d35fe36c777791a3f7ba13def484e2d3908aff722fad468fb\
             21696de95d0be911c2d3174f8afcc201035f7b6d8e69402de5451618c21a535f\
             a9d7bfc5b8dd9fc243f8cf927db31322d6e881eaa91a996170e657a05a266426\
             d98c88003f8477c1227094a0d9fa1e8c4024309ce1ecccb5210035d47ac72e8a",
        );
        let got = test_public_key()
            .encrypt_oaep_sha1_with_seed(&message, &seed)
            .unwrap();
        assert_eq!(got, expected);
        assert_eq!(decrypt_oaep_sha1_test_key(&got).unwrap(), message);
    }

    #[test]
    fn random_seed_wrap_unwraps_with_test_key() {
        let key = AudioKey::generate();
        let wrapped = test_public_key().encrypt_oaep_sha1(key.key()).unwrap();
        assert_eq!(wrapped.len(), 128);
        assert_eq!(decrypt_oaep_sha1_test_key(&wrapped).unwrap(), key.key());
    }

    #[test]
    fn apple_wrap_is_256_bytes() {
        let wrapped = RsaPublicKey::apple_raop()
            .encrypt_oaep_sha1(&[7u8; 16])
            .unwrap();
        assert_eq!(wrapped.len(), 256);
    }

    #[test]
    fn oaep_rejects_long_message() {
        // 1024-bit key: at most 128 - 42 = 86 bytes.
        assert!(test_public_key().encrypt_oaep_sha1(&[0; 87]).is_err());
        assert!(test_public_key().encrypt_oaep_sha1(&[0; 86]).is_ok());
    }

    /// NIST SP 800-38A F.2.1 (CBC-AES128.Encrypt), first two blocks. Also
    /// checked on this machine with
    /// `openssl enc -aes-128-cbc -nopad -K 2b7e...4f3c -iv 0001...0e0f`.
    #[test]
    fn cbc_matches_nist_vector() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let mut data = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        AudioKey::from_parts(key, iv).encrypt_payload(&mut data);
        assert_eq!(
            data,
            hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2")
        );
    }

    #[test]
    fn tail_is_left_clear_and_iv_restarts_each_packet() {
        let k = AudioKey::from_parts([1; 16], [2; 16]);
        let original: Vec<u8> = (0..1412u32).map(|i| i as u8).collect();
        let mut a = original.clone();
        let mut b = original.clone();
        k.encrypt_payload(&mut a);
        k.encrypt_payload(&mut b);
        assert_eq!(a, b, "each packet starts again from the session IV");
        // 1412 = 88 * 16 + 4
        assert_eq!(a[1408..], original[1408..]);
        assert_ne!(a[..16], original[..16]);
        decrypt_payload(&[1; 16], &[2; 16], &mut a);
        assert_eq!(a, original);
    }

    #[test]
    fn debug_does_not_print_key() {
        let k = AudioKey::from_parts([0xAB; 16], [0xCD; 16]);
        assert!(!format!("{k:?}").contains("171"));
        assert!(!format!("{k:?}").to_lowercase().contains("ab"));
    }
}
