//! pair-verify, server side (`raop_handler_pairverify`, and
//! `pairing_session_handshake`, `_get_signature`, `_finish` in `lib/pairing.c`).
//!
//! Step 1 (`01 00 00 00 | X25519 pub | Ed25519 pub`, 68 bytes): we make an
//! X25519 key, sign `our X25519 | their X25519` and send `our X25519 |
//! AES-CTR(signature)`. Step 2 (`00 00 00 00 | AES-CTR(their signature)`, 68
//! bytes): the same key stream, 64 bytes on, must reveal their signature of
//! `their X25519 | our X25519`.
//!
//! This proves the device holds the Ed25519 key it named. Whether that key
//! may skip the code is the caller's decision (a key remembered from a code
//! pairing); this module does not decide it.

use aes::Aes128;
use cipher::{KeyIvInit, StreamCipher};
use ed25519_dalek::{Signature, VerifyingKey};
use x25519_dalek::{PublicKey, StaticSecret};

use super::{sha512_16, Identity};

type Ctr = ctr::Ctr128BE<Aes128>;

/// Request length of both steps.
pub const REQUEST_LEN: usize = 4 + 32 + 32;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("malformed pair-verify request")]
    Malformed,
    #[error("step out of order")]
    OutOfOrder,
    #[error("key agreement failed")]
    KeyAgreement,
    #[error("signature did not verify")]
    BadSignature,
}

/// Step 1's request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub x25519: [u8; 32],
    /// The Ed25519 key the device says it is.
    pub ed25519: [u8; 32],
}

/// Parse a pair-verify body: `Ok(Some(hello))` for step 1, `Ok(None)` for
/// step 2 (its signature is in [`step2_signature`]).
pub fn parse(body: &[u8]) -> Result<Option<Hello>, VerifyError> {
    match body.first() {
        Some(1) if body.len() == REQUEST_LEN => {
            let mut x = [0u8; 32];
            let mut e = [0u8; 32];
            x.copy_from_slice(&body[4..36]);
            e.copy_from_slice(&body[36..68]);
            Ok(Some(Hello {
                x25519: x,
                ed25519: e,
            }))
        }
        Some(0) if body.len() == REQUEST_LEN => Ok(None),
        _ => Err(VerifyError::Malformed),
    }
}

/// The 64 encrypted signature bytes of a step 2 body.
pub fn step2_signature(body: &[u8]) -> Result<&[u8; 64], VerifyError> {
    if body.first() != Some(&0) || body.len() != REQUEST_LEN {
        return Err(VerifyError::Malformed);
    }
    body[4..68].try_into().map_err(|_| VerifyError::Malformed)
}

/// After step 1.
pub struct PairVerify {
    hello: Hello,
    ours: [u8; 32],
    secret: [u8; 32],
}

impl std::fmt::Debug for PairVerify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairVerify").finish_non_exhaustive()
    }
}

fn keystream(secret: &[u8; 32]) -> Ctr {
    let key = sha512_16(&[b"Pair-Verify-AES-Key", secret]);
    let iv = sha512_16(&[b"Pair-Verify-AES-IV", secret]);
    Ctr::new(&key.into(), &iv.into())
}

impl PairVerify {
    /// Step 1, with a fresh X25519 key. Returns the state and the 96-byte
    /// answer.
    pub fn step1(identity: &Identity, hello: Hello) -> Result<(Self, [u8; 96]), VerifyError> {
        let ephemeral = StaticSecret::random_from_rng(rand::rngs::OsRng);
        Self::step1_with(identity, hello, ephemeral.to_bytes())
    }

    /// Step 1 with our X25519 secret given (tests).
    pub(crate) fn step1_with(
        identity: &Identity,
        hello: Hello,
        our_secret: [u8; 32],
    ) -> Result<(Self, [u8; 96]), VerifyError> {
        let ours = StaticSecret::from(our_secret);
        let our_pub = PublicKey::from(&ours).to_bytes();
        let shared = ours.diffie_hellman(&PublicKey::from(hello.x25519));
        // A low-order point gives an all-zero secret, known to anyone.
        // (UxPlay carries on with whatever OpenSSL left; we refuse.)
        if !shared.was_contributory() {
            return Err(VerifyError::KeyAgreement);
        }
        let secret = shared.to_bytes();
        let mut msg = [0u8; 64];
        msg[..32].copy_from_slice(&our_pub);
        msg[32..].copy_from_slice(&hello.x25519);
        let mut sig = identity.sign(&msg);
        keystream(&secret).apply_keystream(&mut sig);
        let mut reply = [0u8; 96];
        reply[..32].copy_from_slice(&our_pub);
        reply[32..].copy_from_slice(&sig);
        Ok((
            Self {
                hello,
                ours: our_pub,
                secret,
            },
            reply,
        ))
    }

    /// The device's Ed25519 key from step 1 (not yet proved).
    pub fn device_key(&self) -> [u8; 32] {
        self.hello.ed25519
    }

    /// Step 2: the device's signature must verify under the key it named.
    /// On success, the shared secret SETUP hashes into the stream key.
    pub fn step2(self, encrypted: &[u8; 64]) -> Result<[u8; 32], VerifyError> {
        let mut ks = keystream(&self.secret);
        // "One fake round for the initial handshake encryption": our own
        // signature used the first 64 bytes of this key stream.
        let mut skip = [0u8; 64];
        ks.apply_keystream(&mut skip);
        let mut sig = *encrypted;
        ks.apply_keystream(&mut sig);
        let mut msg = [0u8; 64];
        msg[..32].copy_from_slice(&self.hello.x25519);
        msg[32..].copy_from_slice(&self.ours);
        let key =
            VerifyingKey::from_bytes(&self.hello.ed25519).map_err(|_| VerifyError::BadSignature)?;
        key.verify_strict(&msg, &Signature::from_bytes(&sig))
            .map_err(|_| VerifyError::BadSignature)?;
        Ok(self.secret)
    }
}

/// The device's side, for tests.
#[cfg(any(test, feature = "test-client"))]
pub(crate) mod client {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// Step 1 body for a device with this X25519 secret and Ed25519 key.
    pub fn hello(x_secret: &[u8; 32], ed: &SigningKey) -> [u8; REQUEST_LEN] {
        let mut b = [0u8; REQUEST_LEN];
        b[0] = 1;
        b[4..36].copy_from_slice(&PublicKey::from(&StaticSecret::from(*x_secret)).to_bytes());
        b[36..68].copy_from_slice(&ed.verifying_key().to_bytes());
        b
    }

    /// Read the server's step 1 answer (checking its signature against
    /// `server_ed`) and make the step 2 body. `None` if the server's
    /// signature is wrong. Also returns the shared secret.
    pub fn finish(
        x_secret: &[u8; 32],
        ed: &SigningKey,
        server_ed: &[u8; 32],
        reply: &[u8; 96],
    ) -> Option<([u8; REQUEST_LEN], [u8; 32])> {
        let ours = StaticSecret::from(*x_secret);
        let our_pub = PublicKey::from(&ours).to_bytes();
        let mut their_pub = [0u8; 32];
        their_pub.copy_from_slice(&reply[..32]);
        let secret = ours.diffie_hellman(&PublicKey::from(their_pub)).to_bytes();
        let mut ks = keystream(&secret);
        let mut sig = [0u8; 64];
        sig.copy_from_slice(&reply[32..]);
        ks.apply_keystream(&mut sig);
        let mut msg = [0u8; 64];
        msg[..32].copy_from_slice(&their_pub);
        msg[32..].copy_from_slice(&our_pub);
        VerifyingKey::from_bytes(server_ed)
            .ok()?
            .verify_strict(&msg, &Signature::from_bytes(&sig))
            .ok()?;
        let mut mine = [0u8; 64];
        mine[..32].copy_from_slice(&our_pub);
        mine[32..].copy_from_slice(&their_pub);
        let mut s = ed.sign(&mine).to_bytes();
        ks.apply_keystream(&mut s);
        let mut body = [0u8; REQUEST_LEN];
        body[4..].copy_from_slice(&s);
        Some((body, secret))
    }
}
