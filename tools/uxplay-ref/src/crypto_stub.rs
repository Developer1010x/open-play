//! Stand-in for `crypto.rs` where OpenSSL's headers were not found:
//! the same API, never reachable, because `crate::crypto()` returns `None`.
#![allow(unused_variables, dead_code)]

/// Stand-in for `Crypto` in `crypto.rs`.
#[derive(Clone, Copy, Debug)]
pub struct Crypto(());
/// Stand-in for `CServer` in `crypto.rs`.
pub struct CServer(());
/// Stand-in for `CSession` in `crypto.rs`.
pub struct CSession<'a>(std::marker::PhantomData<&'a ()>);
/// Stand-in for `CMirror` in `crypto.rs`.
pub struct CMirror(());

impl Crypto {
    /// `srp_create_salted_verification_key` (a random salt): `(salt, v)`.
    pub fn srp_salted_verifier(self, user: &str, password: &[u8]) -> (Vec<u8>, Vec<u8>) {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// `srp_create_server_ephemeral_key` (rfc5054 mode): `B`.
    pub fn srp_server_public(self, v: &[u8], b: &[u8]) -> Vec<u8> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// `srp_verifier_new` then `srp_verifier_verify_session` with `client_m`:
    /// `(B, K, Some(H_AMK) if M matched)`. `None` if the C refused A.
    pub fn srp_verify(
        self,
        user: &str,
        s: &[u8],
        v: &[u8],
        a: &[u8],
        b: &[u8],
        client_m: &[u8; 20],
    ) -> Option<crate::SrpRun> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// A C pairing server: Ed25519 key from `device_id`, as UxPlay does
    /// without a key file.
    pub fn server(self, device_id: &str) -> CServer {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// `mirror_buffer_t` with the stream key and `streamConnectionID`.
    pub fn mirror(self, aeskey: &[u8; 16], stream_connection_id: u64) -> CMirror {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
}

impl CServer {
    pub fn public_key(&self) -> [u8; 32] {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    pub fn session(&self) -> CSession<'_> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
}

impl CSession<'_> {
    /// `srp_new_user`: `(salt, B)`, or the C's error code.
    pub fn pin_step1(&mut self, user: &str, pin: &str) -> Result<(Vec<u8>, Vec<u8>), i32> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// `srp_validate_proof` with a 20-byte proof (patch 0001's length): the
    /// server's 20-byte proof, or `None`.
    pub fn pin_step2(&mut self, a: &[u8], m1: &[u8; 20]) -> Option<[u8; 20]> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// `srp_confirm_pair_setup`: the server's `(epk, tag)`, or `None`.
    pub fn pin_step3(&mut self, epk: &[u8; 32], tag: &[u8; 16]) -> Option<([u8; 32], [u8; 16])> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// pair-verify step 1: the 96-byte answer.
    pub fn verify_step1(&mut self, x25519: &[u8; 32], ed25519: &[u8; 32]) -> [u8; 96] {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// pair-verify step 2: did the signature verify?
    pub fn verify_step2(&mut self, encrypted_sig: &[u8; 64]) -> bool {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
    /// The X25519 shared secret, once step 1 ran.
    pub fn ecdh_secret(&self) -> Option<[u8; 32]> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
}

impl CMirror {
    /// `mirror_buffer_decrypt` of one packet's payload.
    pub fn decrypt(&mut self, payload: &[u8]) -> Vec<u8> {
        unreachable!("uxplay-ref was built without OpenSSL")
    }
}
