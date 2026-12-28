//! SRP-6a, server side, as UxPlay 1.73.7 does it (`lib/srp.c`, from csrp,
//! with `APPLE_VARIANT` and `rfc5054_compat = 1`; `lib/pairing.c`).
//!
//! Ported from csrp (<https://github.com/cocagne/csrp>), whose licence asks for
//! this notice in copies:
//!
//! The MIT License (MIT)
//!
//! Copyright (c) 2013 Tom Cocagne
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of
//! this software and associated documentation files (the "Software"), to deal in
//! the Software without restriction, including without limitation the rights to
//! use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
//! of the Software, and to permit persons to whom the Software is furnished to do
//! so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
//!
//! ===========================================================================
//! updated (2023) by fduncanh to replace deprecated openssl SHA* hash functions
//! modified (2023) by fduncanh for use with Apple's pair-setup-pin protocol
//!
//! SHA-1 and the 2048-bit group of `pairing.h`. What differs from a textbook
//! SRP-6a, all as in the C:
//!
//! - `k = H(PAD(N) | PAD(g))` and `u = H(PAD(A) | PAD(B))`, padded to the
//!   length of N (RFC 5054);
//! - `x = H(s | H(I ":" P))` and the proof `M = H(H(N) ^ H(g) | H(I) | s | A |
//!   B | K)` hash every number in its shortest big-endian form (`BN_bn2bin`);
//! - the session key is 40 bytes, Apple's: `K = H(S | 0x00000000) | H(S |
//!   0x00000001)`;
//! - `B` is sent in its shortest form too, so it can be under 256 bytes.
//!
//! Checked against the C in this module's tests (`tools/uxplay-ref`).

use num_bigint::BigUint;
use num_traits::Zero;
use sha1::{Digest, Sha1};

use super::srp_group::{G, N_HEX};

/// Session key length: two SHA-1 digests (Apple variant).
pub const SESSION_KEY_LEN: usize = 40;
/// Salt length UxPlay uses (`SRP_SALT_SIZE`).
pub const SALT_LEN: usize = 16;
/// Verifier length UxPlay requires (`SRP_VERIFIER_SIZE`).
pub const VERIFIER_LEN: usize = 256;
/// The longest user name UxPlay takes (`SRP_USERNAME_SIZE`).
pub const MAX_USER_LEN: usize = 24;
/// Proof length: one SHA-1 digest.
pub const PROOF_LEN: usize = 20;

pub(crate) struct Group {
    pub n: BigUint,
    pub g: BigUint,
    /// `len(N)` in bytes.
    pub len: usize,
}

pub(crate) fn group() -> &'static Group {
    static GROUP: std::sync::OnceLock<Group> = std::sync::OnceLock::new();
    GROUP.get_or_init(|| {
        let n = BigUint::parse_bytes(N_HEX.as_bytes(), 16).expect("generated hex");
        let len = n.to_bytes_be().len();
        Group {
            n,
            g: BigUint::from(G),
            len,
        }
    })
}

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut h = Sha1::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// `BN_bn2bin`: shortest big-endian form (empty for zero).
pub(crate) fn min_bytes(n: &BigUint) -> Vec<u8> {
    if n.is_zero() {
        Vec::new()
    } else {
        n.to_bytes_be()
    }
}

/// Left-padded to `len` bytes; `None` if longer.
fn pad(n: &BigUint, len: usize) -> Option<Vec<u8>> {
    let b = min_bytes(n);
    if b.len() > len {
        return None;
    }
    let mut out = vec![0u8; len - b.len()];
    out.extend_from_slice(&b);
    Some(out)
}

/// `H_nn_rfc5054(N, a, b)`.
fn h_nn_padded(grp: &Group, a: &BigUint, b: &BigUint) -> Option<BigUint> {
    let pa = pad(a, grp.len)?;
    let pb = pad(b, grp.len)?;
    Some(BigUint::from_bytes_be(&sha1(&[&pa, &pb])))
}

/// `calculate_x`.
pub(crate) fn x(salt: &[u8], user: &str, password: &[u8]) -> BigUint {
    let inner = sha1(&[user.as_bytes(), b":", password]);
    let s = min_bytes(&BigUint::from_bytes_be(salt));
    BigUint::from_bytes_be(&sha1(&[&s, &inner]))
}

/// `k`.
pub(crate) fn k(grp: &Group) -> BigUint {
    h_nn_padded(grp, &grp.n, &grp.g).expect("N and g fit in len(N)")
}

/// The verifier `v = g^x mod N` for a salt, as `srp_create_salted_verification_key`
/// computes it after drawing the salt. Shortest form.
pub fn verifier(salt: &[u8], user: &str, password: &[u8]) -> Vec<u8> {
    verifier_in(group(), salt, user, password)
}

pub(crate) fn verifier_in(grp: &Group, salt: &[u8], user: &str, password: &[u8]) -> Vec<u8> {
    min_bytes(&grp.g.modpow(&x(salt, user, password), &grp.n))
}

/// `hash_session_key` (Apple variant).
fn session_key(s: &BigUint) -> [u8; SESSION_KEY_LEN] {
    let sb = min_bytes(s);
    let mut out = [0u8; SESSION_KEY_LEN];
    out[..20].copy_from_slice(&sha1(&[&sb, &[0, 0, 0, 0]]));
    out[20..].copy_from_slice(&sha1(&[&sb, &[0, 0, 0, 1]]));
    out
}

/// `calculate_M`.
fn proof_m(grp: &Group, user: &str, s: &BigUint, a: &BigUint, b: &BigUint, key: &[u8]) -> [u8; 20] {
    let hn = sha1(&[&min_bytes(&grp.n)]);
    let hg = sha1(&[&min_bytes(&grp.g)]);
    let mut hxor = [0u8; 20];
    for i in 0..20 {
        hxor[i] = hn[i] ^ hg[i];
    }
    let hi = sha1(&[user.as_bytes()]);
    sha1(&[&hxor, &hi, &min_bytes(s), &min_bytes(a), &min_bytes(b), key])
}

/// `calculate_H_AMK`.
fn proof_hamk(a: &BigUint, m: &[u8; 20], key: &[u8]) -> [u8; 20] {
    sha1(&[&min_bytes(a), m, key])
}

/// `B = (k*v + g^b) mod N` (`srp_create_server_ephemeral_key`, rfc5054 mode).
pub fn server_public(verifier: &[u8], private_b: &[u8]) -> Vec<u8> {
    min_bytes(&server_public_in(
        group(),
        &BigUint::from_bytes_be(verifier),
        &BigUint::from_bytes_be(private_b),
    ))
}

pub(crate) fn server_public_in(grp: &Group, v: &BigUint, b: &BigUint) -> BigUint {
    ((k(grp) * v) % &grp.n + grp.g.modpow(b, &grp.n)) % &grp.n
}

/// `u` and the premaster secret `S = (A * v^u)^b mod N` (RFC 5054 2.6);
/// `None` if `A` is longer than N.
pub(crate) fn premaster_in(
    grp: &Group,
    v: &BigUint,
    b: &BigUint,
    a: &BigUint,
    big_b: &BigUint,
) -> Option<(BigUint, BigUint)> {
    let u = h_nn_padded(grp, a, big_b)?;
    let s = ((a * v.modpow(&u, &grp.n)) % &grp.n).modpow(b, &grp.n);
    Some((u, s))
}

/// The server's side once the client's `A` and proof are in
/// (`srp_verifier_new` and `srp_verifier_verify_session`).
pub struct Verified {
    /// `K`, 40 bytes.
    pub session_key: [u8; SESSION_KEY_LEN],
    /// `H(A | M | K)`: the server's proof (the C sends its first 20 bytes,
    /// which is all of it).
    pub server_proof: [u8; PROOF_LEN],
}

/// Why step 2 failed. Deliberately says nothing about which check failed to
/// the peer; the caller answers 470 either way.
#[derive(Debug, PartialEq, Eq)]
pub enum SrpError {
    /// `A % N == 0`, or `A` longer than N (the C's `u` computation fails).
    BadPublic,
    /// The client's proof did not match: the wrong code, or a forgery.
    WrongProof,
}

/// Check the client's proof and compute the session key. `client_proof`
/// must be exactly [`PROOF_LEN`] bytes (the caller checks the length).
pub fn verify(
    user: &str,
    salt: &[u8],
    verifier: &[u8],
    private_b: &[u8],
    client_a: &[u8],
    client_proof: &[u8; PROOF_LEN],
) -> Result<Verified, SrpError> {
    let grp = group();
    let s = BigUint::from_bytes_be(salt);
    let v = BigUint::from_bytes_be(verifier);
    let a = BigUint::from_bytes_be(client_a);
    let b = BigUint::from_bytes_be(private_b);
    if (&a % &grp.n).is_zero() {
        return Err(SrpError::BadPublic);
    }
    let big_b = server_public_in(grp, &v, &b);
    let (_, s_shared) = premaster_in(grp, &v, &b, &a, &big_b).ok_or(SrpError::BadPublic)?;
    let key = session_key(&s_shared);
    let m = proof_m(grp, user, &s, &a, &big_b, &key);
    if !ct_eq(&m, client_proof) {
        return Err(SrpError::WrongProof);
    }
    Ok(Verified {
        session_key: key,
        server_proof: proof_hamk(&a, &m, &key),
    })
}

/// Constant-time equality of two equal-length byte strings.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The client's side, for tests: an independent computation from the
/// password (`S = (B - k*g^x)^(a + u*x)`), so a mistake shared by
/// [`verify`] and [`server_public`] cannot pass unnoticed.
#[cfg(any(test, feature = "test-client"))]
pub(crate) mod client {
    use super::*;

    pub struct Client {
        pub a_pub: Vec<u8>,
        pub proof: [u8; PROOF_LEN],
        pub session_key: [u8; SESSION_KEY_LEN],
        pub expected_server_proof: [u8; PROOF_LEN],
    }

    pub fn respond(
        user: &str,
        password: &[u8],
        salt: &[u8],
        server_b: &[u8],
        private_a: &[u8],
    ) -> Client {
        let grp = group();
        let a = BigUint::from_bytes_be(private_a);
        let big_a = grp.g.modpow(&a, &grp.n);
        let big_b = BigUint::from_bytes_be(server_b);
        let u = h_nn_padded(grp, &big_a, &big_b).expect("fits");
        let xx = x(salt, user, password);
        let kgx = (k(grp) * grp.g.modpow(&xx, &grp.n)) % &grp.n;
        let base = (&big_b + &grp.n - kgx) % &grp.n;
        let s_shared = base.modpow(&(&a + &u * &xx), &grp.n);
        let key = session_key(&s_shared);
        let m = proof_m(
            grp,
            user,
            &BigUint::from_bytes_be(salt),
            &big_a,
            &big_b,
            &key,
        );
        Client {
            a_pub: min_bytes(&big_a),
            proof: m,
            session_key: key,
            expected_server_proof: proof_hamk(&big_a, &m, &key),
        }
    }
}
