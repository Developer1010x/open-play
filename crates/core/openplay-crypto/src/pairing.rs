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
use tracing::warn;

use anyhow::{anyhow, Result};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, CryptoRng, Rng, RngCore};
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
        Self::start_with_rng(side, code, receiver_fingerprint, OsRng)
    }

    /// [`Self::start`] with the randomness passed in. Private: production always
    /// gets `OsRng` (which is what `spake2`'s own `start_a`/`start_b` use); the
    /// fixed-seed vectors in `pairing/fixtures.rs` are the only other caller.
    fn start_with_rng(
        side: Side,
        code: &str,
        receiver_fingerprint: &str,
        rng: impl CryptoRng + RngCore,
    ) -> (Self, String) {
        let fingerprint = normalise(receiver_fingerprint);
        let password = Password::new(code.as_bytes());
        let sender = Identity::new(b"openplay-sender");
        let receiver = Identity::new(format!("openplay-receiver:{fingerprint}").as_bytes());
        let (state, message) = match side {
            Side::Sender => {
                Spake2::<Ed25519Group>::start_a_with_rng(&password, &sender, &receiver, rng)
            }
            Side::Receiver => {
                Spake2::<Ed25519Group>::start_b_with_rng(&password, &sender, &receiver, rng)
            }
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

/// The id a sender shows to ONE receiver: a keyed hash of its private install id
/// and that receiver's certificate fingerprint. Two receivers get two unrelated
/// ids, so they cannot tell they were visited by the same sender.
pub fn sender_id_for(install_id: &str, receiver_fingerprint: &str) -> String {
    let fingerprint = normalise(receiver_fingerprint);
    let digest = mac(
        install_id.as_bytes(),
        &[b"sender-id", fingerprint.as_bytes()],
    )
    .finalize()
    .into_bytes();
    format!("openplay-{}", &to_hex(&digest)[..32])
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
    /// A store kept in the file at `path`. Nothing is read or written here.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Secret remembered for `peer`. If the file cannot be read, we treat it as
    /// none. The only cost is entering the code once.
    pub fn secret(&self, peer: &str) -> Option<String> {
        let _guard = lock();
        self.load().unwrap_or_default().remove(&normalise_key(peer))
    }

    /// Saves `secret` for `peer`, in place of any older one.
    pub fn remember(&self, peer: &str, secret: &str) -> io::Result<()> {
        let _guard = lock();
        let mut all = self.load()?;
        all.insert(normalise_key(peer), secret.to_string());
        write_private(&self.path, &serde_json::to_vec(&all)?)
    }

    /// Removes the secret of `peer`. The file is rewritten only if there was one.
    pub fn forget(&self, peer: &str) -> io::Result<()> {
        let _guard = lock();
        let mut all = self.load()?;
        if all.remove(&normalise_key(peer)).is_some() {
            write_private(&self.path, &serde_json::to_vec(&all)?)?;
        }
        Ok(())
    }

    /// Removes the file. A file that is not there is not an error.
    pub fn forget_all(&self) -> io::Result<()> {
        let _guard = lock();
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// How many peers are remembered. A file that cannot be read counts as none.
    pub fn count(&self) -> usize {
        let _guard = lock();
        self.load().unwrap_or_default().len()
    }

    /// A missing file is an empty store. A file which exists but cannot be
    /// read or parsed is an error, never an empty map: writing that back
    /// would erase every other remembered device. An unparsable file is moved
    /// aside so the data can be recovered: to `<name>.corrupt`, or if that is
    /// taken by an earlier damaged file, to `<name>.corrupt.1`, `.2`, and so on
    /// (see [`MAX_DAMAGED_COPIES`]). A second damage must never destroy the first
    /// backup, which may hold the only copy of the remembered devices.
    fn load(&self) -> io::Result<BTreeMap<String, String>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => {
                warn!(path = %self.path.display(), "Cannot read remembered devices: {e}");
                return Err(e);
            }
        };
        serde_json::from_slice(&bytes).map_err(|e| {
            let aside = self.damaged_copy_path();
            let moved = std::fs::rename(&self.path, &aside);
            warn!(
                path = %self.path.display(),
                moved = moved.is_ok(),
                "Remembered devices file is damaged ({e}); kept as {}",
                aside.display()
            );
            io::Error::new(io::ErrorKind::InvalidData, e)
        })
    }

    /// Where to move a damaged file: the first of `<name>.corrupt`,
    /// `<name>.corrupt.1`, ... that does not exist yet. With all of them taken
    /// the LAST slot is reused, so the oldest copies (the likeliest to hold real
    /// data) are kept and only the newest damage is replaced.
    fn damaged_copy_path(&self) -> PathBuf {
        let slot = |n: u32| {
            let mut name = self.path.clone().into_os_string();
            if n == 0 {
                name.push(".corrupt");
            } else {
                name.push(format!(".corrupt.{n}"));
            }
            PathBuf::from(name)
        };
        (0..MAX_DAMAGED_COPIES)
            .map(slot)
            .find(|candidate| !candidate.exists())
            .unwrap_or_else(|| slot(MAX_DAMAGED_COPIES - 1))
    }
}

/// How many damaged copies of one pairing file are kept before the newest slot
/// is reused. Small on purpose: these files hold secrets (mode 0600) and should
/// not pile up.
const MAX_DAMAGED_COPIES: u32 = 8;

/// One writer at a time in this process, so that two load-modify-write
/// sequences cannot lose an update or bring back a forgotten device.
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Fingerprints may come with or without colons. Identifiers never have them.
fn normalise_key(peer: &str) -> String {
    peer.chars()
        .filter(|c| *c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Writes a secret to the file at `path`, readable by its owner only, in place
/// of an older one and in one step. On Windows, being inside the user's profile
/// is what keeps other users out.
pub fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Write to a side file first and then rename. If there is a crash or the
    // disk is full, the old file remains as it was, not half written.
    // A stale side file (maybe with loose permissions, maybe a symlink) is
    // removed and the new one created exclusively with mode 0600.
    let temporary = path.with_extension("tmp");
    match std::fs::remove_file(&temporary) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

// A path from this file, not from the module: openplay-crypto-jni compiles this
// file in with `#[path]`, and there the module directory would be wrong.
#[cfg(all(test, not(target_os = "android")))]
#[path = "pairing/fixtures.rs"]
mod fixtures;

#[cfg(test)]
mod tests {
    #[test]
    fn a_sender_shows_each_receiver_a_different_id() {
        let a = super::sender_id_for("install-1", &"aa".repeat(32));
        let b = super::sender_id_for("install-1", &"bb".repeat(32));
        assert_ne!(a, b, "two receivers must not see the same id");
        assert_eq!(a, super::sender_id_for("install-1", &"AA".repeat(32)));
        assert_ne!(a, super::sender_id_for("install-2", &"aa".repeat(32)));
        assert!(a.starts_with("openplay-") && a.len() == "openplay-".len() + 32);
        assert!(!a.contains("install-1"));
    }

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

    #[test]
    fn a_damaged_file_is_kept_and_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paired.json");
        let store = PairedStore::new(path.clone());
        std::fs::write(&path, b"{ not json, but precious").unwrap();
        assert!(store.remember("a", "s").is_err());
        let kept = dir.path().join("paired.json.corrupt");
        assert_eq!(std::fs::read(&kept).unwrap(), b"{ not json, but precious");
        assert!(!path.exists());
        // The store is usable again afterwards, and the copy is untouched.
        store.remember("a", "s").unwrap();
        assert_eq!(store.secret("a").as_deref(), Some("s"));
        assert_eq!(std::fs::read(&kept).unwrap(), b"{ not json, but precious");
    }

    #[test]
    fn a_failed_read_is_an_error_not_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paired.json");
        std::fs::create_dir(&path).unwrap(); // exists, but cannot be read as a file
        assert!(PairedStore::new(path).remember("a", "s").is_err());
    }

    #[test]
    fn concurrent_remembers_all_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paired.json");
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let store = PairedStore::new(path.clone());
                std::thread::spawn(move || store.remember(&format!("p{i}"), "s").unwrap())
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(PairedStore::new(path).count(), 16);
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_loose_or_symlinked_temp_file_is_not_reused() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paired.json");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        symlink(&victim, dir.path().join("paired.tmp")).unwrap();
        PairedStore::new(path.clone()).remember("a", "s").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
