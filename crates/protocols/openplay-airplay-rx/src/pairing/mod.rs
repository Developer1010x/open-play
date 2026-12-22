//! Pairing, server side: pair-setup-pin (SRP-6a with a code) and
//! pair-verify (X25519, Ed25519, AES-CTR), as UxPlay 1.73.7 does them
//! (`lib/pairing.c`, `lib/srp.c`, `lib/crypto.c`).
//!
//! Pure computation: no I/O, no policy. Who may pair, and whether a key is
//! remembered, is the caller's decision (see `crate::gate`). Legacy
//! `/pair-setup` (no code) is not ported: UxPlay with OpenPlay's patch 0003
//! never served it, and neither does this crate.
//!
//! Checked against UxPlay's C in `tests.rs` where OpenSSL's headers are found
//! (`tools/uxplay-ref`), and with an independent client always.

pub mod pin;
pub mod srp;
pub mod verify;
#[rustfmt::skip]
mod srp_group;

#[cfg(test)]
mod tests;

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha512};

/// The receiver's long-term Ed25519 key: its `pk` in the mDNS TXT records and
/// in `/info`, what it signs pair-verify with, and what it gives a device
/// that pairs with the code. Keep it across runs, or every device has to
/// pair again.
#[derive(Clone)]
pub struct Identity {
    key: SigningKey,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the secret half.
        f.debug_struct("Identity").finish_non_exhaustive()
    }
}

impl Identity {
    /// From a stored 32-byte secret.
    pub fn from_secret(secret: [u8; 32]) -> Self {
        Self {
            key: SigningKey::from_bytes(&secret),
        }
    }

    /// A new random key.
    pub fn generate() -> Self {
        let mut secret = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut secret);
        Self::from_secret(secret)
    }

    /// The 32-byte secret, to store (mode 0600, like OpenPlay's other keys).
    pub fn secret(&self) -> [u8; 32] {
        self.key.to_bytes()
    }

    /// The public key.
    pub fn public(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    pub(crate) fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.key.sign(msg).to_bytes()
    }
}

/// `SHA-512(parts...)`; UxPlay's `sha_*` in `crypto.c` is SHA-512.
pub(crate) fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut h = Sha512::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// The first 16 bytes of `SHA-512(parts...)`.
pub(crate) fn sha512_16(parts: &[&[u8]]) -> [u8; 16] {
    let full = sha512(parts);
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    out
}

/// The stream key SETUP gives the mirror and audio streams: FairPlay's
/// 16-byte key, hashed with pair-verify's shared secret when there was one
/// (`raop_handler_setup`: `SHA-512(aeskey | ecdh_secret)`, first 16 bytes).
pub fn stream_key(fairplay_key: &[u8; 16], ecdh_secret: Option<&[u8; 32]>) -> [u8; 16] {
    match ecdh_secret {
        Some(secret) => sha512_16(&[fairplay_key, secret]),
        None => *fairplay_key,
    }
}
