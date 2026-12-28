//! Plain Rust face of `pairing.rs`, shaped for a foreign caller: opaque numeric
//! handles, bytes in and out, and an [`ErrorCode`] for every failure. The JNI
//! layer (`jni_api.rs`) only converts arrays and turns errors into exceptions;
//! every rule is here, where host tests can reach it.
//!
//! Every text crossing this boundary is the exact ASCII text `pairing.rs` uses:
//! the code (`"123456"`), the certificate fingerprint (any case, colons or not),
//! SPAKE2 messages, proofs and nonces (lower-case hex, as on the wire) and the
//! remembered secret (hex). Bytes rather than Java strings so that the caller
//! can wipe the code and the secret after use, which a `String` cannot be.
//!
//! Two kinds of handle, one number space:
//! - A **code exchange** ([`Registry::start_receiver`], [`Registry::start_sender`]).
//!   The receiver's code is made inside its handle and never taken from the
//!   caller, so no two receiver handles can be started with one code: each
//!   handle is one guess at a code nobody else is checking.
//! - A **remembered device** ([`Registry::auth_start`]). Same shape: the nonce
//!   is made inside the handle, the other end's proof is checked once, and a
//!   receiver proves only after the sender's proof checked out.
//!
//! The rules both keep:
//! - One guess. The first check spends it; a wrong proof leaves the handle
//!   unusable except for [`Registry::free`], and a second check is refused
//!   whatever the first one said.
//! - A receiver proves only after it has checked the sender's proof, in the
//!   order of `gate.rs` (`crates/apps/openplay-receiver/src/net/gate.rs:217`
//!   then `:226`, and `:267` then `:282`). A sender may prove first, as
//!   `handshake.rs` does.
//! - Handles are never reused. A freed, unknown or never-issued handle is
//!   [`ErrorCode::UnknownHandle`], so a double free is an error and not UB.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use zeroize::Zeroizing;

use crate::pairing::{self, CodeExchange, SessionKey, Side};

/// Why a call failed. The numbers are part of the interface to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ErrorCode {
    /// Never issued, or already freed.
    UnknownHandle = 1,
    /// Called out of order or on the wrong kind of handle, for example a
    /// proof before `finish`.
    WrongState = 2,
    /// The one guess of this handle is used up: a wrong proof was checked, a
    /// proof was already checked, or `finish` failed earlier. Start a new one.
    Spent = 3,
    /// An argument is not valid: not ASCII, a side other than 0 or 1, or a code
    /// which is not six digits.
    BadInput = 4,
    /// The other end's SPAKE2 message could not be used. The handle is spent.
    BadPeerMessage = 5,
    /// Rust panicked. Only the JNI layer reports this.
    Panic = 6,
}

impl ErrorCode {
    /// The upper-case name that goes into the Java exception message.
    pub fn name(self) -> &'static str {
        match self {
            ErrorCode::UnknownHandle => "UNKNOWN_HANDLE",
            ErrorCode::WrongState => "WRONG_STATE",
            ErrorCode::Spent => "SPENT",
            ErrorCode::BadInput => "BAD_INPUT",
            ErrorCode::BadPeerMessage => "BAD_PEER_MESSAGE",
            ErrorCode::Panic => "PANIC",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "openplay pairing error {} {}", *self as i32, self.name())
    }
}

impl std::error::Error for ErrorCode {}

pub type Result<T> = std::result::Result<T, ErrorCode>;

/// `0` is the sender, `1` the receiver, as in the Kotlin signatures.
pub fn side_from_int(side: i32) -> Result<Side> {
    match side {
        0 => Ok(Side::Sender),
        1 => Ok(Side::Receiver),
        _ => Err(ErrorCode::BadInput),
    }
}

fn other(side: Side) -> Side {
    match side {
        Side::Sender => Side::Receiver,
        Side::Receiver => Side::Sender,
    }
}

fn text(bytes: &[u8]) -> Result<&str> {
    if !bytes.is_ascii() {
        return Err(ErrorCode::BadInput);
    }
    std::str::from_utf8(bytes).map_err(|_| ErrorCode::BadInput)
}

/// 32 random bytes as 64 hex characters (`pairing.rs:52`), for an install id.
pub fn random_hex() -> Vec<u8> {
    pairing::random_hex().into_bytes()
}

/// The id a sender shows one receiver (`pairing.rs:126`). `install_id` is
/// private to the sender and never sent.
pub fn sender_id_for(install_id: &[u8], receiver_fingerprint: &[u8]) -> Result<Vec<u8>> {
    Ok(pairing::sender_id_for(text(install_id)?, text(receiver_fingerprint)?).into_bytes())
}

enum CodeState {
    /// Our message is out, the other end's not yet in.
    Started(CodeExchange),
    /// Both messages in, the other end's proof not checked yet.
    Keyed(SessionKey),
    /// The other end proved the same code.
    Verified(SessionKey),
    /// The guess is used up. Only `free` is left.
    Spent,
}

enum AuthState {
    /// Waiting for the other end's nonce, then its proof.
    Open,
    /// The other end proved the secret.
    Verified,
    /// The one check is used up.
    Spent,
}

enum Entry {
    Code {
        side: Side,
        /// Our SPAKE2 message. Public: it goes on the wire as it is.
        message: Vec<u8>,
        /// The receiver's code, to show on screen until the proof is checked.
        /// `None` on a sender, whose typed code is never handed back.
        code: Option<Zeroizing<String>>,
        state: CodeState,
    },
    Remembered {
        side: Side,
        secret: Zeroizing<String>,
        fingerprint: String,
        nonce: String,
        peer_nonce: Option<String>,
        state: AuthState,
    },
}

/// Open handles. The app uses [`registry`]; tests make their own.
pub struct Registry {
    next: AtomicU64,
    entries: Mutex<BTreeMap<u64, Entry>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    /// An empty registry. The first handle it gives out is 1.
    pub const fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// A panic elsewhere must not lock every later call out; the map itself is
    /// never left half-updated, each change is a single insert or replace.
    fn entries(&self) -> MutexGuard<'_, BTreeMap<u64, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn insert(&self, entry: Entry) -> Result<i64> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let handle = i64::try_from(id).map_err(|_| ErrorCode::WrongState)?;
        self.entries().insert(id, entry);
        Ok(handle)
    }

    /// The receiver's side of a code exchange (`pairing.rs:67`), with a new
    /// code made here (`pairing.rs:46`). Show [`Registry::code`], send
    /// [`Registry::message`].
    pub fn start_receiver(&self, own_fingerprint: &[u8]) -> Result<i64> {
        let fingerprint = text(own_fingerprint)?;
        let code = Zeroizing::new(pairing::generate_code());
        let (exchange, message) = CodeExchange::start(Side::Receiver, &code, fingerprint);
        self.insert(Entry::Code {
            side: Side::Receiver,
            message: message.into_bytes(),
            code: Some(code),
            state: CodeState::Started(exchange),
        })
    }

    /// The sender's side, with the code the person typed. A code which is not
    /// six digits is refused without spending anything.
    pub fn start_sender(&self, typed_code: &[u8], receiver_fingerprint: &[u8]) -> Result<i64> {
        if typed_code.len() != pairing::CODE_DIGITS || !typed_code.iter().all(u8::is_ascii_digit) {
            return Err(ErrorCode::BadInput);
        }
        let (exchange, message) =
            CodeExchange::start(Side::Sender, text(typed_code)?, text(receiver_fingerprint)?);
        self.insert(Entry::Code {
            side: Side::Sender,
            message: message.into_bytes(),
            code: None,
            state: CodeState::Started(exchange),
        })
    }

    /// The code a receiver handle shows. Gone once the proof has been checked.
    pub fn code(&self, handle: i64) -> Result<Zeroizing<Vec<u8>>> {
        let mut entries = self.entries();
        match lookup(&mut entries, handle)? {
            Entry::Code {
                code: Some(code), ..
            } => Ok(Zeroizing::new(code.as_bytes().to_vec())),
            Entry::Code {
                side: Side::Receiver,
                ..
            } => Err(ErrorCode::Spent),
            _ => Err(ErrorCode::WrongState),
        }
    }

    /// Our SPAKE2 message, to send to the other end.
    pub fn message(&self, handle: i64) -> Result<Vec<u8>> {
        let mut entries = self.entries();
        match lookup(&mut entries, handle)? {
            Entry::Code { message, .. } => Ok(message.clone()),
            Entry::Remembered { .. } => Err(ErrorCode::WrongState),
        }
    }

    /// Takes in the other end's message (`pairing.rs:83`). A message which
    /// cannot be used spends the handle: the exchange state is consumed.
    pub fn finish(&self, handle: i64, peer_message: &[u8]) -> Result<()> {
        let peer = text(peer_message);
        let mut entries = self.entries();
        let Entry::Code { state, .. } = lookup(&mut entries, handle)? else {
            return Err(ErrorCode::WrongState);
        };
        let exchange = match std::mem::replace(state, CodeState::Spent) {
            CodeState::Started(exchange) => exchange,
            previous => {
                *state = previous;
                return Err(ErrorCode::WrongState);
            }
        };
        let peer = peer?;
        let key = exchange
            .finish(peer)
            .map_err(|_| ErrorCode::BadPeerMessage)?;
        *state = CodeState::Keyed(key);
        Ok(())
    }

    /// This end's proof of the code, bound to the fingerprint given at start
    /// (`pairing.rs:104`). A sender may prove first; a receiver only after the
    /// sender's proof checked out.
    pub fn make_proof(&self, handle: i64) -> Result<Vec<u8>> {
        let mut entries = self.entries();
        let Entry::Code { side, state, .. } = lookup(&mut entries, handle)? else {
            return Err(ErrorCode::WrongState);
        };
        let key = match (&*state, *side) {
            (CodeState::Verified(key), _) | (CodeState::Keyed(key), Side::Sender) => key,
            (CodeState::Spent, _) => return Err(ErrorCode::Spent),
            _ => return Err(ErrorCode::WrongState),
        };
        Ok(key.proof(*side).into_bytes())
    }

    /// Checks the other end's proof (`pairing.rs:109`). This is the one guess:
    /// `Ok(false)` spends the handle, and any second check is [`ErrorCode::Spent`].
    pub fn check_proof(&self, handle: i64, proof: &[u8]) -> Result<bool> {
        let mut entries = self.entries();
        let Entry::Code {
            side, code, state, ..
        } = lookup(&mut entries, handle)?
        else {
            return Err(ErrorCode::WrongState);
        };
        let key = match std::mem::replace(state, CodeState::Spent) {
            CodeState::Keyed(key) => key,
            CodeState::Verified(_) | CodeState::Spent => return Err(ErrorCode::Spent),
            previous @ CodeState::Started(_) => {
                *state = previous;
                return Err(ErrorCode::WrongState);
            }
        };
        // The guess is being used: the code has nothing left to do on screen.
        *code = None;
        // Malformed text counts as a wrong proof: the guess is spent either way.
        let right = text(proof).is_ok_and(|proof| key.verify(other(*side), proof));
        if right {
            *state = CodeState::Verified(key);
        }
        Ok(right)
    }

    /// The secret to save for next time (`pairing.rs:114`), only once the other
    /// end has proved the code.
    pub fn remembered_secret(&self, handle: i64) -> Result<Zeroizing<Vec<u8>>> {
        let mut entries = self.entries();
        match lookup(&mut entries, handle)? {
            Entry::Code {
                state: CodeState::Verified(key),
                ..
            } => Ok(Zeroizing::new(key.remembered_secret().into_bytes())),
            Entry::Code {
                state: CodeState::Spent,
                ..
            } => Err(ErrorCode::Spent),
            _ => Err(ErrorCode::WrongState),
        }
    }

    /// Starts the remembered-device check with a saved `secret`. A fresh nonce
    /// is made here; send it with [`Registry::auth_nonce`].
    pub fn auth_start(&self, side: i32, secret: &[u8], receiver_fingerprint: &[u8]) -> Result<i64> {
        let side = side_from_int(side)?;
        let secret = Zeroizing::new(text(secret)?.to_string());
        let fingerprint = text(receiver_fingerprint)?.to_string();
        self.insert(Entry::Remembered {
            side,
            secret,
            fingerprint,
            nonce: pairing::random_hex(),
            peer_nonce: None,
            state: AuthState::Open,
        })
    }

    /// This end's nonce: the receiver's goes in `AuthChallenge`, the sender's in
    /// `AuthResponse`.
    pub fn auth_nonce(&self, handle: i64) -> Result<Vec<u8>> {
        let mut entries = self.entries();
        match lookup(&mut entries, handle)? {
            Entry::Remembered { nonce, .. } => Ok(nonce.clone().into_bytes()),
            Entry::Code { .. } => Err(ErrorCode::WrongState),
        }
    }

    /// The other end's nonce, once. Needed before proving or checking.
    pub fn auth_set_peer_nonce(&self, handle: i64, peer_nonce: &[u8]) -> Result<()> {
        let peer_nonce = text(peer_nonce);
        let mut entries = self.entries();
        let Entry::Remembered {
            peer_nonce: slot, ..
        } = lookup(&mut entries, handle)?
        else {
            return Err(ErrorCode::WrongState);
        };
        if slot.is_some() {
            return Err(ErrorCode::WrongState);
        }
        let peer_nonce = peer_nonce?;
        if peer_nonce.is_empty() {
            return Err(ErrorCode::BadInput);
        }
        *slot = Some(peer_nonce.to_string());
        Ok(())
    }

    /// This end's proof of the secret, tied to both nonces (`pairing.rs:139`).
    /// A sender may prove first; a receiver only after the sender's proof passed.
    pub fn auth_proof(&self, handle: i64) -> Result<Vec<u8>> {
        let mut entries = self.entries();
        let Entry::Remembered {
            side,
            secret,
            fingerprint,
            nonce,
            peer_nonce,
            state,
        } = lookup(&mut entries, handle)?
        else {
            return Err(ErrorCode::WrongState);
        };
        match (&*state, *side) {
            (AuthState::Verified, _) | (AuthState::Open, Side::Sender) => {}
            (AuthState::Spent, _) => return Err(ErrorCode::Spent),
            (AuthState::Open, Side::Receiver) => return Err(ErrorCode::WrongState),
        }
        let Some(peer_nonce) = peer_nonce else {
            return Err(ErrorCode::WrongState);
        };
        let (receiver_nonce, sender_nonce) = nonces(*side, nonce, peer_nonce);
        Ok(
            pairing::auth_proof(secret, *side, receiver_nonce, sender_nonce, fingerprint)
                .into_bytes(),
        )
    }

    /// Checks the other end's proof (`pairing.rs:152`). One check per handle:
    /// `Ok(false)` spends it, and any second check is [`ErrorCode::Spent`].
    pub fn auth_check(&self, handle: i64, proof: &[u8]) -> Result<bool> {
        let mut entries = self.entries();
        let Entry::Remembered {
            side,
            secret,
            fingerprint,
            nonce,
            peer_nonce,
            state,
        } = lookup(&mut entries, handle)?
        else {
            return Err(ErrorCode::WrongState);
        };
        if !matches!(state, AuthState::Open) {
            *state = AuthState::Spent;
            return Err(ErrorCode::Spent);
        }
        let Some(peer_nonce) = peer_nonce else {
            return Err(ErrorCode::WrongState);
        };
        let (receiver_nonce, sender_nonce) = nonces(*side, nonce, peer_nonce);
        let peer = other(*side);
        let right = text(proof).is_ok_and(|proof| {
            pairing::verify_auth_proof(
                secret,
                peer,
                receiver_nonce,
                sender_nonce,
                fingerprint,
                proof,
            )
        });
        *state = if right {
            AuthState::Verified
        } else {
            AuthState::Spent
        };
        Ok(right)
    }

    /// Ends the handle and drops what it holds. Exactly once per handle.
    pub fn free(&self, handle: i64) -> Result<()> {
        let id = u64::try_from(handle).map_err(|_| ErrorCode::UnknownHandle)?;
        self.entries()
            .remove(&id)
            .map(drop)
            .ok_or(ErrorCode::UnknownHandle)
    }

    #[cfg(test)]
    fn open_count(&self) -> usize {
        self.entries().len()
    }
}

/// (receiver nonce, sender nonce) from this end's view.
fn nonces<'a>(side: Side, own: &'a str, peer: &'a str) -> (&'a str, &'a str) {
    match side {
        Side::Receiver => (own, peer),
        Side::Sender => (peer, own),
    }
}

fn lookup(entries: &mut BTreeMap<u64, Entry>, handle: i64) -> Result<&mut Entry> {
    let id = u64::try_from(handle).map_err(|_| ErrorCode::UnknownHandle)?;
    entries.get_mut(&id).ok_or(ErrorCode::UnknownHandle)
}

static REGISTRY: Registry = Registry::new();

/// The process-wide registry behind the JNI functions.
pub fn registry() -> &'static Registry {
    &REGISTRY
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENDER: i32 = 0;
    const RECEIVER: i32 = 1;
    const FP: &[u8] = b"AA:BB:CC:DD";

    fn code_of(reg: &Registry, receiver: i64) -> Vec<u8> {
        reg.code(receiver).unwrap().to_vec()
    }

    /// Runs both ends up to `finish`, as the wire does, the sender typing the
    /// receiver's own code. Returns (sender, receiver).
    fn keyed(reg: &Registry) -> (i64, i64) {
        let r = reg.start_receiver(FP).unwrap();
        let s = reg.start_sender(&code_of(reg, r), b"aabbccdd").unwrap();
        reg.finish(s, &reg.message(r).unwrap()).unwrap();
        reg.finish(r, &reg.message(s).unwrap()).unwrap();
        (s, r)
    }

    fn wrong_code(reg: &Registry, r: i64) -> Vec<u8> {
        let mut wrong = code_of(reg, r);
        wrong[0] = if wrong[0] == b'0' { b'1' } else { b'0' };
        wrong
    }

    #[test]
    fn the_right_code_pairs_both_ends() {
        let reg = Registry::new();
        let (s, r) = keyed(&reg);
        // Wire order: the sender proves first, the receiver checks then proves.
        let pin_proof = reg.make_proof(s).unwrap();
        assert!(reg.check_proof(r, &pin_proof).unwrap());
        let confirm = reg.make_proof(r).unwrap();
        assert!(reg.check_proof(s, &confirm).unwrap());
        let a = reg.remembered_secret(s).unwrap();
        let b = reg.remembered_secret(r).unwrap();
        assert_eq!(*a, *b);
        assert_eq!(a.len(), 64);
        reg.free(s).unwrap();
        reg.free(r).unwrap();
        assert_eq!(reg.open_count(), 0);
    }

    #[test]
    fn a_wrong_code_is_refused_and_spends_the_handle() {
        let reg = Registry::new();
        let r = reg.start_receiver(FP).unwrap();
        let s = reg.start_sender(&wrong_code(&reg, r), FP).unwrap();
        reg.finish(s, &reg.message(r).unwrap()).unwrap();
        reg.finish(r, &reg.message(s).unwrap()).unwrap();
        let pin_proof = reg.make_proof(s).unwrap();
        assert!(!reg.check_proof(r, &pin_proof).unwrap());
        assert_eq!(reg.make_proof(r), Err(ErrorCode::Spent));
        assert_eq!(reg.remembered_secret(r).err(), Some(ErrorCode::Spent));
        assert_eq!(reg.check_proof(r, &pin_proof), Err(ErrorCode::Spent));
        assert_eq!(reg.code(r).err(), Some(ErrorCode::Spent));
    }

    #[test]
    fn a_second_guess_on_one_handle_is_refused() {
        let reg = Registry::new();
        let (s, r) = keyed(&reg);
        let pin_proof = reg.make_proof(s).unwrap();
        assert!(!reg.check_proof(r, b"00").unwrap());
        // Even the right proof, second time round, gets nothing.
        assert_eq!(reg.check_proof(r, &pin_proof), Err(ErrorCode::Spent));
        assert_eq!(reg.make_proof(r), Err(ErrorCode::Spent));
    }

    #[test]
    fn a_right_proof_cannot_be_checked_twice() {
        let reg = Registry::new();
        let (s, r) = keyed(&reg);
        let pin_proof = reg.make_proof(s).unwrap();
        assert!(reg.check_proof(r, &pin_proof).unwrap());
        assert_eq!(reg.check_proof(r, &pin_proof), Err(ErrorCode::Spent));
        assert_eq!(reg.remembered_secret(r).err(), Some(ErrorCode::Spent));
    }

    /// The receiver's code comes only from `start_receiver`, which takes none
    /// (the type-level guarantee: there is no receiver start with a code
    /// parameter). Each handle draws its own code, the code is not handed back
    /// once checked, and a sender handle never hands its typed code back.
    #[test]
    fn receiver_handles_never_share_a_code() {
        let reg = Registry::new();
        let receivers: Vec<i64> = (0..50).map(|_| reg.start_receiver(FP).unwrap()).collect();
        let codes: std::collections::BTreeSet<Vec<u8>> =
            receivers.iter().map(|&r| code_of(&reg, r)).collect();
        // 50 draws from a million: one code for all would mean it is not per handle.
        assert!(codes.len() > 1);
        for code in &codes {
            assert!(code.len() == pairing::CODE_DIGITS && code.iter().all(u8::is_ascii_digit));
        }
        // A sender with receiver A's code pairs with A, and not with B.
        let (a, b) = (receivers[0], receivers[1]);
        let code_a = code_of(&reg, a);
        if code_a != code_of(&reg, b) {
            for (r, expect) in [(a, true), (b, false)] {
                let s = reg.start_sender(&code_a, FP).unwrap();
                reg.finish(s, &reg.message(r).unwrap()).unwrap();
                reg.finish(r, &reg.message(s).unwrap()).unwrap();
                assert_eq!(reg.check_proof(r, &reg.make_proof(s).unwrap()), Ok(expect));
            }
        }
        let s = reg.start_sender(b"123456", FP).unwrap();
        assert_eq!(reg.code(s).err(), Some(ErrorCode::WrongState));
    }

    #[test]
    fn the_right_code_over_another_certificate_is_refused() {
        let reg = Registry::new();
        let r = reg.start_receiver(FP).unwrap();
        let s = reg.start_sender(&code_of(&reg, r), b"DD:EE:FF").unwrap();
        reg.finish(s, &reg.message(r).unwrap()).unwrap();
        reg.finish(r, &reg.message(s).unwrap()).unwrap();
        assert!(!reg.check_proof(r, &reg.make_proof(s).unwrap()).unwrap());
    }

    #[test]
    fn a_receiver_does_not_prove_before_checking() {
        let reg = Registry::new();
        let (_, r) = keyed(&reg);
        assert_eq!(reg.make_proof(r), Err(ErrorCode::WrongState));
        assert_eq!(reg.remembered_secret(r).err(), Some(ErrorCode::WrongState));
    }

    #[test]
    fn a_proof_cannot_be_reflected_to_its_author() {
        let reg = Registry::new();
        let (s, _) = keyed(&reg);
        let own = reg.make_proof(s).unwrap();
        assert!(!reg.check_proof(s, &own).unwrap());
    }

    #[test]
    fn calls_out_of_order_or_on_the_wrong_kind_are_refused() {
        let reg = Registry::new();
        let s = reg.start_sender(b"123456", FP).unwrap();
        assert_eq!(reg.make_proof(s), Err(ErrorCode::WrongState));
        assert_eq!(reg.check_proof(s, b"00"), Err(ErrorCode::WrongState));
        assert_eq!(reg.remembered_secret(s).err(), Some(ErrorCode::WrongState));
        assert_eq!(reg.auth_nonce(s), Err(ErrorCode::WrongState));
        assert_eq!(reg.auth_check(s, b"00"), Err(ErrorCode::WrongState));
        let r = reg.start_receiver(FP).unwrap();
        let msg = reg.message(r).unwrap();
        reg.finish(s, &msg).unwrap();
        assert_eq!(reg.finish(s, &msg), Err(ErrorCode::WrongState));
        let h = reg.auth_start(SENDER, b"secret", FP).unwrap();
        assert_eq!(reg.message(h), Err(ErrorCode::WrongState));
        assert_eq!(reg.finish(h, &msg), Err(ErrorCode::WrongState));
        assert_eq!(reg.code(h).err(), Some(ErrorCode::WrongState));
    }

    #[test]
    fn a_bad_peer_message_spends_the_handle() {
        let reg = Registry::new();
        let s = reg.start_sender(b"123456", FP).unwrap();
        assert_eq!(reg.finish(s, b"not hex"), Err(ErrorCode::BadPeerMessage));
        assert_eq!(reg.make_proof(s), Err(ErrorCode::Spent));
        let s = reg.start_sender(b"123456", FP).unwrap();
        assert_eq!(reg.finish(s, "é".as_bytes()), Err(ErrorCode::BadInput));
        assert_eq!(reg.make_proof(s), Err(ErrorCode::Spent));
    }

    #[test]
    fn double_free_and_stale_handles_are_errors() {
        let reg = Registry::new();
        let s = reg.start_sender(b"123456", FP).unwrap();
        reg.free(s).unwrap();
        assert_eq!(reg.free(s), Err(ErrorCode::UnknownHandle));
        assert_eq!(reg.make_proof(s), Err(ErrorCode::UnknownHandle));
        assert_eq!(reg.finish(s, b"00"), Err(ErrorCode::UnknownHandle));
        let h = reg.auth_start(RECEIVER, b"secret", FP).unwrap();
        reg.free(h).unwrap();
        assert_eq!(reg.free(h), Err(ErrorCode::UnknownHandle));
        assert_eq!(reg.auth_check(h, b"00"), Err(ErrorCode::UnknownHandle));
        for never in [0, -1, i64::MIN, i64::MAX] {
            assert_eq!(reg.free(never), Err(ErrorCode::UnknownHandle));
            assert_eq!(reg.check_proof(never, b"00"), Err(ErrorCode::UnknownHandle));
        }
        // A new handle never takes the number of a freed one.
        let again = reg.start_sender(b"123456", FP).unwrap();
        assert!(again != s && again != h);
    }

    #[test]
    fn bad_arguments_are_refused() {
        let reg = Registry::new();
        for code in [&b""[..], b"12345", b"1234567", b"12345a", b"12 456"] {
            assert_eq!(reg.start_sender(code, FP).err(), Some(ErrorCode::BadInput));
        }
        assert_eq!(
            reg.start_sender(b"123456", &[0xff]).err(),
            Some(ErrorCode::BadInput)
        );
        assert_eq!(reg.start_receiver(&[0xff]).err(), Some(ErrorCode::BadInput));
        assert_eq!(reg.auth_start(2, b"s", FP).err(), Some(ErrorCode::BadInput));
        assert_eq!(
            reg.auth_start(SENDER, &[0xff], FP).err(),
            Some(ErrorCode::BadInput)
        );
        assert_eq!(reg.open_count(), 0);
    }

    /// Both ends of a remembered device, nonces exchanged in wire order.
    /// Returns (sender, receiver).
    fn remembered(reg: &Registry, sender_secret: &[u8], receiver_secret: &[u8]) -> (i64, i64) {
        let r = reg.auth_start(RECEIVER, receiver_secret, FP).unwrap();
        let s = reg.auth_start(SENDER, sender_secret, b"aabbccdd").unwrap();
        // AuthChallenge{nonce}: the sender learns the receiver's nonce.
        reg.auth_set_peer_nonce(s, &reg.auth_nonce(r).unwrap())
            .unwrap();
        // AuthResponse{nonce, proof}: the receiver learns the sender's.
        reg.auth_set_peer_nonce(r, &reg.auth_nonce(s).unwrap())
            .unwrap();
        (s, r)
    }

    #[test]
    fn a_remembered_device_proves_in_gate_order() {
        let reg = Registry::new();
        let (s, r) = remembered(&reg, b"secret", b"secret");
        // The receiver may not prove before the sender's proof has passed.
        assert_eq!(reg.auth_proof(r), Err(ErrorCode::WrongState));
        assert!(reg.auth_check(r, &reg.auth_proof(s).unwrap()).unwrap());
        assert!(reg.auth_check(s, &reg.auth_proof(r).unwrap()).unwrap());
        // One check per handle.
        assert_eq!(reg.auth_check(r, b"00"), Err(ErrorCode::Spent));
        assert_eq!(reg.auth_proof(r), Err(ErrorCode::Spent));
    }

    #[test]
    fn a_wrong_remembered_secret_is_refused_and_spends_the_handle() {
        let reg = Registry::new();
        let (s, r) = remembered(&reg, b"other", b"secret");
        let proof = reg.auth_proof(s).unwrap();
        assert!(!reg.auth_check(r, &proof).unwrap());
        assert_eq!(reg.auth_proof(r), Err(ErrorCode::Spent));
        assert_eq!(reg.auth_check(r, &proof), Err(ErrorCode::Spent));
    }

    #[test]
    fn a_remembered_proof_is_tied_to_the_nonces_and_the_peer_nonce_is_set_once() {
        let reg = Registry::new();
        let r = reg.auth_start(RECEIVER, b"secret", FP).unwrap();
        let s = reg.auth_start(SENDER, b"secret", FP).unwrap();
        // The sender answers a different challenge than the receiver issued.
        reg.auth_set_peer_nonce(s, b"replayed").unwrap();
        reg.auth_set_peer_nonce(r, &reg.auth_nonce(s).unwrap())
            .unwrap();
        assert_eq!(
            reg.auth_set_peer_nonce(r, b"again"),
            Err(ErrorCode::WrongState)
        );
        assert!(!reg.auth_check(r, &reg.auth_proof(s).unwrap()).unwrap());
        // No check or proof before the other end's nonce is known.
        let h = reg.auth_start(RECEIVER, b"secret", FP).unwrap();
        assert_eq!(reg.auth_check(h, b"00"), Err(ErrorCode::WrongState));
        assert_eq!(reg.auth_set_peer_nonce(h, b""), Err(ErrorCode::BadInput));
        // Two handles never share a nonce.
        assert_ne!(reg.auth_nonce(r).unwrap(), reg.auth_nonce(h).unwrap());
    }

    #[test]
    fn a_proof_of_the_secret_cannot_be_reflected() {
        let reg = Registry::new();
        let (s, _) = remembered(&reg, b"secret", b"secret");
        assert!(!reg.auth_check(s, &reg.auth_proof(s).unwrap()).unwrap());
    }

    #[test]
    fn nonces_and_sender_ids_have_their_shapes() {
        let nonce = random_hex();
        assert!(nonce.len() == 64 && nonce.iter().all(u8::is_ascii_hexdigit));
        let id = sender_id_for(b"install-1", FP).unwrap();
        assert!(id.starts_with(b"openplay-"));
    }

    #[test]
    fn the_global_registry_keeps_its_rules() {
        let reg = registry();
        let r = reg.start_receiver(FP).unwrap();
        assert!(r > 0);
        reg.free(r).unwrap();
        assert_eq!(reg.free(r), Err(ErrorCode::UnknownHandle));
    }
}

/// Against the real `openplay-crypto` crate the desktop apps link, not the
/// copy compiled in here. Host only: on Android this dev-dependency would bring
/// ring and aws-lc-sys back (see Cargo.toml).
#[cfg(all(test, not(target_os = "android")))]
mod against_openplay_crypto {
    use super::*;
    use openplay_crypto::pairing as desktop;

    const FP: &str = "AA:BB:CC:DD";

    fn desktop_side(side: Side) -> desktop::Side {
        match side {
            Side::Sender => desktop::Side::Sender,
            Side::Receiver => desktop::Side::Receiver,
        }
    }

    #[test]
    fn deterministic_outputs_match() {
        assert_eq!(
            sender_id_for(b"install-1", FP.as_bytes()).unwrap(),
            desktop::sender_id_for("install-1", "aabbccdd").into_bytes()
        );
        for side in [Side::Sender, Side::Receiver] {
            assert_eq!(
                pairing::auth_proof("secret", side, "r1", "s1", FP),
                desktop::auth_proof("secret", desktop_side(side), "r1", "s1", FP)
            );
        }
    }

    /// The SPAKE2 exchange takes its randomness from OsRng and cannot be
    /// seeded, so instead each facade side pairs with the desktop crate's other
    /// side, and both must end with the same remembered secret.
    #[test]
    fn a_facade_receiver_pairs_with_a_desktop_sender() {
        let reg = Registry::new();
        let r = reg.start_receiver(FP.as_bytes()).unwrap();
        let code = String::from_utf8(reg.code(r).unwrap().to_vec()).unwrap();
        let (sender, to_receiver) = desktop::CodeExchange::start(desktop::Side::Sender, &code, FP);
        let message = String::from_utf8(reg.message(r).unwrap()).unwrap();
        let key = sender.finish(&message).unwrap();
        reg.finish(r, to_receiver.as_bytes()).unwrap();
        assert!(reg
            .check_proof(r, key.proof(desktop::Side::Sender).as_bytes())
            .unwrap());
        let confirm = String::from_utf8(reg.make_proof(r).unwrap()).unwrap();
        assert!(key.verify(desktop::Side::Receiver, &confirm));
        assert_eq!(
            *reg.remembered_secret(r).unwrap(),
            key.remembered_secret().into_bytes()
        );
    }

    #[test]
    fn a_facade_sender_pairs_with_a_desktop_receiver_and_not_with_a_wrong_code() {
        for (typed, expect) in [("424242", true), ("424243", false)] {
            let reg = Registry::new();
            let s = reg.start_sender(typed.as_bytes(), FP.as_bytes()).unwrap();
            let (receiver, to_sender) =
                desktop::CodeExchange::start(desktop::Side::Receiver, "424242", "aa:bb:cc:dd");
            reg.finish(s, to_sender.as_bytes()).unwrap();
            let message = String::from_utf8(reg.message(s).unwrap()).unwrap();
            let key = receiver.finish(&message).unwrap();
            let pin_proof = String::from_utf8(reg.make_proof(s).unwrap()).unwrap();
            assert_eq!(key.verify(desktop::Side::Sender, &pin_proof), expect);
            if expect {
                assert!(reg
                    .check_proof(s, key.proof(desktop::Side::Receiver).as_bytes())
                    .unwrap());
                assert_eq!(
                    *reg.remembered_secret(s).unwrap(),
                    key.remembered_secret().into_bytes()
                );
            }
        }
    }

    #[test]
    fn a_remembered_handle_matches_the_desktop_gate() {
        let reg = Registry::new();
        let s = reg.auth_start(0, b"secret", FP.as_bytes()).unwrap();
        reg.auth_set_peer_nonce(s, b"receiver-nonce").unwrap();
        let sender_nonce = String::from_utf8(reg.auth_nonce(s).unwrap()).unwrap();
        let proof = String::from_utf8(reg.auth_proof(s).unwrap()).unwrap();
        assert!(desktop::verify_auth_proof(
            "secret",
            desktop::Side::Sender,
            "receiver-nonce",
            &sender_nonce,
            FP,
            &proof
        ));
        let theirs = desktop::auth_proof(
            "secret",
            desktop::Side::Receiver,
            "receiver-nonce",
            &sender_nonce,
            FP,
        );
        assert!(reg.auth_check(s, theirs.as_bytes()).unwrap());
    }
}
