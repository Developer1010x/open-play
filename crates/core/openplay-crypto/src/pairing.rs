//! Approval by code: the receiver shows a short code and the user types it at
//! the sender. Also holds the long-term secret which lets a remembered device
//! skip the code.
//!
//! The code is never sent over the network. It is used as the password of a
//! SPAKE2 exchange. So one attempt gives only one guess, and a recording of the
//! exchange cannot be searched offline. The receiver's certificate fingerprint
//! is also mixed in. A machine relaying in between with its own certificate
//! gets a different key and fails.
//!
//! This authenticates both ends to each other. It does not replace the
//! receiver's Allow prompt.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, Rng, RngCore};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

/// Number of digits in an approval code.
pub const CODE_DIGITS: usize = 6;

/// Which end made a proof. It goes inside the proof, so one end's proof cannot
/// be sent back to it as the other end's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Sender,
    Receiver,
}

impl Side {
    fn label(self) -> &'static [u8] {
        match self {
            Side::Sender => b"sender",
            Side::Receiver => b"receiver",
        }
    }
}

/// Makes a new random code, zero-padded to [`CODE_DIGITS`].
pub fn generate_code() -> String {
    let n: u32 = OsRng.gen_range(0..10u32.pow(CODE_DIGITS as u32));
    format!("{n:0width$}", width = CODE_DIGITS)
}

/// 32 random bytes in hex, used for nonces and device identifiers.
pub fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    to_hex(&bytes)
}

/// One end of the code exchange, after sending its message and before receiving
/// the other one.
pub struct CodeExchange {
    state: Spake2<Ed25519Group>,
    fingerprint: String,
}

impl CodeExchange {
    /// Starts an exchange and returns the message to be sent to the other end.
    pub fn start(side: Side, code: &str, receiver_fingerprint: &str) -> (Self, String) {
        let fingerprint = normalise(receiver_fingerprint);
        let password = Password::new(code.as_bytes());
        let sender = Identity::new(b"openplay-sender");
        let receiver = Identity::new(format!("openplay-receiver:{fingerprint}").as_bytes());
        let (state, message) = match side {
            Side::Sender => Spake2::<Ed25519Group>::start_a(&password, &sender, &receiver),
            Side::Receiver => Spake2::<Ed25519Group>::start_b(&password, &sender, &receiver),
        };
        (Self { state, fingerprint }, to_hex(&message))
    }

    /// Combines the other end's message into a shared key.
    ///
    /// Success here does not mean the code was correct. Different codes give
    /// different keys, and only [`SessionKey::verify`] will show that.
    pub fn finish(self, peer_message: &str) -> Result<SessionKey> {
        let peer = from_hex(peer_message).ok_or_else(|| anyhow!("malformed pairing message"))?;
        let key = self
            .state
            .finish(&peer)
            .map_err(|e| anyhow!("pairing exchange failed: {e:?}"))?;
        Ok(SessionKey {
            key,
            fingerprint: self.fingerprint,
        })
    }
}

/// The key which both ends get if they used the same code.
pub struct SessionKey {
    key: Vec<u8>,
    fingerprint: String,
}

impl SessionKey {
    /// Proof that `side` has this key.
    pub fn proof(&self, side: Side) -> String {
        to_hex(&mac(&self.key, &self.parts(side)).finalize().into_bytes())
    }

    /// Verifies a proof which claims to be from `side`.
    pub fn verify(&self, side: Side, proof: &str) -> bool {
        from_hex(proof).is_some_and(|p| mac(&self.key, &self.parts(side)).verify_slice(&p).is_ok())
    }

    /// The secret both ends save, to recognise each other next time.
    pub fn remembered_secret(&self) -> String {
        to_hex(&mac(&self.key, &[b"remember"]).finalize().into_bytes())
    }

    fn parts(&self, side: Side) -> [&[u8]; 3] {
        [b"confirm", side.label(), self.fingerprint.as_bytes()]
    }
}

/// Proof that `side` has a remembered `secret`. It is tied to the two nonces of
/// this connection, so it cannot be replayed.
pub fn auth_proof(
    secret: &str,
    side: Side,
    receiver_nonce: &str,
    sender_nonce: &str,
    receiver_fingerprint: &str,
) -> String {
    let fingerprint = normalise(receiver_fingerprint);
    let parts = auth_parts(side, receiver_nonce, sender_nonce, &fingerprint);
    to_hex(&mac(secret.as_bytes(), &parts).finalize().into_bytes())
}

/// Verifies an [`auth_proof`].
pub fn verify_auth_proof(
    secret: &str,
    side: Side,
    receiver_nonce: &str,
    sender_nonce: &str,
    receiver_fingerprint: &str,
    proof: &str,
) -> bool {
    let fingerprint = normalise(receiver_fingerprint);
    let parts = auth_parts(side, receiver_nonce, sender_nonce, &fingerprint);
    from_hex(proof).is_some_and(|p| mac(secret.as_bytes(), &parts).verify_slice(&p).is_ok())
}

fn auth_parts<'a>(
    side: Side,
    receiver_nonce: &'a str,
    sender_nonce: &'a str,
    fingerprint: &'a str,
) -> [&'a [u8]; 5] {
    [
        b"auth",
        side.label(),
        receiver_nonce.as_bytes(),
        sender_nonce.as_bytes(),
        fingerprint.as_bytes(),
    ]
}

/// HMAC over parts with length prefix, so that two different lists of parts never collide.
fn mac(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part);
    }
    mac
}

fn normalise(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Remembered secrets, one for each peer, kept in an owner-only JSON file.
///
/// The receiver uses the sender identifier as the key. The sender uses the
/// receiver fingerprint.
#[derive(Debug, Clone)]
pub struct PairedStore {
    path: PathBuf,
}

impl PairedStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Secret remembered for `peer`. If the file cannot be read, we treat it as
    /// none. The only cost is entering the code once.
    pub fn secret(&self, peer: &str) -> Option<String> {
        self.load().remove(&normalise_key(peer))
    }

    pub fn remember(&self, peer: &str, secret: &str) -> io::Result<()> {
        let mut all = self.load();
        all.insert(normalise_key(peer), secret.to_string());
        write_private(&self.path, &serde_json::to_vec(&all)?)
    }

    pub fn forget(&self, peer: &str) -> io::Result<()> {
        let mut all = self.load();
        if all.remove(&normalise_key(peer)).is_some() {
            write_private(&self.path, &serde_json::to_vec(&all)?)?;
        }
        Ok(())
    }

    pub fn forget_all(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn count(&self) -> usize {
        self.load().len()
    }

    fn load(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
}

/// Fingerprints may come with or without colons. Identifiers never have them.
fn normalise_key(peer: &str) -> String {
    peer.chars()
        .filter(|c| *c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Write to a side file first and then rename. If there is a crash or the
    // disk is full, the old file remains as it was, not half written.
    let temporary = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temporary)?.write_all(contents)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "AA:BB:CC";

    fn exchange(
        sender_code: &str,
        receiver_code: &str,
        sender_fp: &str,
        receiver_fp: &str,
    ) -> (SessionKey, SessionKey) {
        let (sender, to_receiver) = CodeExchange::start(Side::Sender, sender_code, sender_fp);
        let (receiver, to_sender) = CodeExchange::start(Side::Receiver, receiver_code, receiver_fp);
        (
            sender.finish(&to_sender).unwrap(),
            receiver.finish(&to_receiver).unwrap(),
        )
    }

    #[test]
    fn the_same_code_gives_both_ends_the_same_secret() {
        let (sender, receiver) = exchange("123456", "123456", FP, "aabbcc");
        assert!(receiver.verify(Side::Sender, &sender.proof(Side::Sender)));
        assert!(sender.verify(Side::Receiver, &receiver.proof(Side::Receiver)));
        assert_eq!(sender.remembered_secret(), receiver.remembered_secret());
    }

    #[test]
    fn a_wrong_code_is_rejected() {
        let (sender, receiver) = exchange("123456", "654321", FP, FP);
        assert!(!receiver.verify(Side::Sender, &sender.proof(Side::Sender)));
    }

    /// A relay which shows its own certificate to the sender.
    #[test]
    fn the_right_code_over_the_wrong_certificate_is_rejected() {
        let (sender, receiver) = exchange("123456", "123456", "DD:EE:FF", FP);
        assert!(!receiver.verify(Side::Sender, &sender.proof(Side::Sender)));
    }

    #[test]
    fn a_proof_cannot_be_reflected_to_its_author() {
        let (sender, _) = exchange("123456", "123456", FP, FP);
        assert!(!sender.verify(Side::Receiver, &sender.proof(Side::Sender)));
    }

    #[test]
    fn a_remembered_proof_is_tied_to_its_nonces() {
        let proof = auth_proof("secret", Side::Sender, "r1", "s1", FP);
        assert!(verify_auth_proof(
            "secret",
            Side::Sender,
            "r1",
            "s1",
            FP,
            &proof
        ));
        assert!(!verify_auth_proof(
            "secret",
            Side::Sender,
            "r2",
            "s1",
            FP,
            &proof
        ));
        assert!(!verify_auth_proof(
            "other",
            Side::Sender,
            "r1",
            "s1",
            FP,
            &proof
        ));
    }

    #[test]
    fn codes_are_six_digits() {
        for _ in 0..100 {
            let code = generate_code();
            assert_eq!(code.len(), CODE_DIGITS);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn the_store_remembers_and_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let store = PairedStore::new(dir.path().join("paired.json"));
        assert_eq!(store.secret("peer"), None);
        store.remember("AA:BB", "s").unwrap();
        assert_eq!(store.secret("aabb").as_deref(), Some("s"));
        assert_eq!(store.count(), 1);
        store.forget("aabb").unwrap();
        assert_eq!(store.count(), 0);
        store.remember("x", "y").unwrap();
        store.forget_all().unwrap();
        store.forget_all().unwrap();
        assert_eq!(store.count(), 0);
    }
}
