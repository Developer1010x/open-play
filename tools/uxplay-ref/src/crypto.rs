//! UxPlay's pairing, SRP and mirror-stream C (`lib/pairing.c`, `lib/srp.c`,
//! `lib/crypto.c`, `lib/mirror_buffer.c`), unmodified, for the tests.
//! Built only where OpenSSL's headers are found.

use std::ffi::{c_char, c_int, c_uchar, c_void, CString};

// SRP_HashAlgorithm SRP_SHA1 and SRP_NGType SRP_NG_2048 in srp.h (the first
// enumerators compiled in; 1024 and 1536 are in an `#if 0`).
const SRP_SHA1: c_int = 0;
const SRP_NG_2048: c_int = 0;

extern "C" {
    fn pairing_init_generate(
        device_id: *const c_char,
        keyfile: *const c_char,
        result: *mut c_int,
    ) -> *mut c_void;
    fn pairing_get_public_key(pairing: *mut c_void, pk: *mut c_uchar);
    fn pairing_destroy(pairing: *mut c_void);
    fn pairing_session_init(pairing: *mut c_void) -> *mut c_void;
    fn pairing_session_destroy(session: *mut c_void);
    fn pairing_session_handshake(
        session: *mut c_void,
        ecdh: *const c_uchar,
        ed: *const c_uchar,
    ) -> c_int;
    fn pairing_session_get_public_key(session: *mut c_void, ecdh: *mut c_uchar) -> c_int;
    fn pairing_session_get_signature(session: *mut c_void, sig: *mut c_uchar) -> c_int;
    fn pairing_session_finish(session: *mut c_void, sig: *const c_uchar) -> c_int;
    fn pairing_get_ecdh_secret_key(session: *mut c_void, secret: *mut c_uchar) -> c_int;
    fn srp_new_user(
        session: *mut c_void,
        pairing: *mut c_void,
        device_id: *const c_char,
        pin: *const c_char,
        salt: *mut *const c_char,
        len_salt: *mut c_int,
        pk: *mut *const c_char,
        len_pk: *mut c_int,
    ) -> c_int;
    fn srp_validate_proof(
        session: *mut c_void,
        pairing: *mut c_void,
        a: *const c_uchar,
        len_a: c_int,
        proof: *mut c_uchar,
        client_proof_len: c_int,
        proof_len: c_int,
    ) -> c_int;
    fn srp_confirm_pair_setup(
        session: *mut c_void,
        pairing: *mut c_void,
        epk: *mut c_uchar,
        tag: *mut c_uchar,
    ) -> c_int;

    fn srp_create_salted_verification_key(
        alg: c_int,
        ng: c_int,
        user: *const c_char,
        password: *const c_uchar,
        len_password: c_int,
        bytes_s: *mut *const c_uchar,
        len_s: *mut c_int,
        bytes_v: *mut *const c_uchar,
        len_v: *mut c_int,
        n_hex: *const c_char,
        g_hex: *const c_char,
    );
    fn srp_create_server_ephemeral_key(
        alg: c_int,
        ng: c_int,
        bytes_v: *const c_uchar,
        len_v: c_int,
        bytes_b: *const c_uchar,
        len_b: c_int,
        bytes_b_pub: *mut *const c_uchar,
        len_b_pub: *mut c_int,
        n_hex: *const c_char,
        g_hex: *const c_char,
        rfc5054_compat: c_int,
    );
    fn srp_verifier_new(
        alg: c_int,
        ng: c_int,
        user: *const c_char,
        bytes_s: *const c_uchar,
        len_s: c_int,
        bytes_v: *const c_uchar,
        len_v: c_int,
        bytes_a: *const c_uchar,
        len_a: c_int,
        bytes_b: *const c_uchar,
        len_b: c_int,
        bytes_b_pub: *mut *const c_uchar,
        len_b_pub: *mut c_int,
        n_hex: *const c_char,
        g_hex: *const c_char,
        rfc5054_compat: c_int,
    ) -> *mut c_void;
    fn srp_verifier_delete(ver: *mut c_void);
    fn srp_verifier_get_session_key(ver: *mut c_void, key_length: *mut c_int) -> *const c_uchar;
    fn srp_verifier_verify_session(
        ver: *mut c_void,
        user_m: *const c_uchar,
        bytes_hamk: *mut *const c_uchar,
    );

    fn mirror_buffer_init(logger: *mut c_void, aeskey: *const c_uchar) -> *mut c_void;
    fn mirror_buffer_init_aes(mb: *mut c_void, stream_connection_id: *const u64);
    fn mirror_buffer_decrypt(
        mb: *mut c_void,
        input: *mut c_uchar,
        output: *mut c_uchar,
        len: c_int,
    );
    fn mirror_buffer_destroy(mb: *mut c_void);
}

/// Handle to the compiled pairing C.
#[derive(Clone, Copy, Debug)]
pub struct Crypto(());

pub(crate) fn get() -> Crypto {
    Crypto(())
}

fn copy_free(ptr: *const u8, len: c_int) -> Vec<u8> {
    if ptr.is_null() || len <= 0 {
        return Vec::new();
    }
    // SAFETY: the C returned a malloc'd buffer of `len` bytes, ours to free.
    let v = unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec();
    // SAFETY: malloc'd by the C, not used again.
    unsafe { libc_free(ptr as *mut c_void) };
    v
}

extern "C" {
    #[link_name = "free"]
    fn libc_free(p: *mut c_void);
}

impl Crypto {
    /// `srp_create_salted_verification_key` (a random salt): `(salt, v)`.
    pub fn srp_salted_verifier(self, user: &str, password: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let u = CString::new(user).expect("no NUL");
        let (mut s, mut ls, mut v, mut lv) = (std::ptr::null(), 0, std::ptr::null(), 0);
        // SAFETY: valid pointers; the C mallocs s and v.
        unsafe {
            srp_create_salted_verification_key(
                SRP_SHA1,
                SRP_NG_2048,
                u.as_ptr(),
                password.as_ptr(),
                password.len() as c_int,
                &mut s,
                &mut ls,
                &mut v,
                &mut lv,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        (copy_free(s, ls), copy_free(v, lv))
    }

    /// `srp_create_server_ephemeral_key` (rfc5054 mode): `B`.
    pub fn srp_server_public(self, v: &[u8], b: &[u8]) -> Vec<u8> {
        let (mut big_b, mut lb) = (std::ptr::null(), 0);
        // SAFETY: valid input slices; the C mallocs B.
        unsafe {
            srp_create_server_ephemeral_key(
                SRP_SHA1,
                SRP_NG_2048,
                v.as_ptr(),
                v.len() as c_int,
                b.as_ptr(),
                b.len() as c_int,
                &mut big_b,
                &mut lb,
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        copy_free(big_b, lb)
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
        let u = CString::new(user).expect("no NUL");
        let (mut big_b, mut lb) = (std::ptr::null(), 0);
        // SAFETY: valid input slices; the C mallocs B (owned by the verifier).
        let ver = unsafe {
            srp_verifier_new(
                SRP_SHA1,
                SRP_NG_2048,
                u.as_ptr(),
                s.as_ptr(),
                s.len() as c_int,
                v.as_ptr(),
                v.len() as c_int,
                a.as_ptr(),
                a.len() as c_int,
                b.as_ptr(),
                b.len() as c_int,
                &mut big_b,
                &mut lb,
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if ver.is_null() {
            return None;
        }
        // SAFETY: B is lb bytes, freed by srp_verifier_delete below.
        let b_pub = unsafe { std::slice::from_raw_parts(big_b, lb as usize) }.to_vec();
        let mut kl = 0;
        // SAFETY: ver is valid; the key lives in it.
        let kp = unsafe { srp_verifier_get_session_key(ver, &mut kl) };
        // SAFETY: kl bytes at kp.
        let key = unsafe { std::slice::from_raw_parts(kp, kl as usize) }.to_vec();
        let mut hamk = std::ptr::null();
        // SAFETY: client_m has the 20 bytes the C compares.
        unsafe { srp_verifier_verify_session(ver, client_m.as_ptr(), &mut hamk) };
        let hamk = if hamk.is_null() {
            None
        } else {
            let mut h = [0u8; 20];
            // SAFETY: H_AMK is at least a SHA-1 digest long.
            h.copy_from_slice(unsafe { std::slice::from_raw_parts(hamk, 20) });
            Some(h)
        };
        // SAFETY: ver from srp_verifier_new, freed once.
        unsafe { srp_verifier_delete(ver) };
        Some((b_pub, key, hamk))
    }

    /// A C pairing server: Ed25519 key from `device_id`, as UxPlay does
    /// without a key file.
    pub fn server(self, device_id: &str) -> CServer {
        let d = CString::new(device_id).expect("no NUL");
        let empty = CString::new("").expect("no NUL");
        let mut res = 0;
        // SAFETY: valid strings; keyfile "" means "derive from device_id".
        let p = unsafe { pairing_init_generate(d.as_ptr(), empty.as_ptr(), &mut res) };
        assert!(!p.is_null() && res == 0);
        CServer(p)
    }

    /// `mirror_buffer_t` with the stream key and `streamConnectionID`.
    pub fn mirror(self, aeskey: &[u8; 16], stream_connection_id: u64) -> CMirror {
        // SAFETY: a 16-byte key; the logger is never used by these functions.
        let mb = unsafe { mirror_buffer_init(std::ptr::null_mut(), aeskey.as_ptr()) };
        assert!(!mb.is_null());
        // SAFETY: mb valid, id read once.
        unsafe { mirror_buffer_init_aes(mb, &stream_connection_id) };
        CMirror(mb)
    }
}

/// `pairing_t`.
pub struct CServer(*mut c_void);

impl CServer {
    /// `pairing_get_public_key`.
    pub fn public_key(&self) -> [u8; 32] {
        let mut pk = [0u8; 32];
        // SAFETY: 32 bytes out.
        unsafe { pairing_get_public_key(self.0, pk.as_mut_ptr()) };
        pk
    }

    /// `pairing_session_init`: a new session of this server.
    pub fn session(&self) -> CSession<'_> {
        // SAFETY: self.0 valid for the session's life ('_).
        let s = unsafe { pairing_session_init(self.0) };
        assert!(!s.is_null());
        CSession { pairing: self, s }
    }
}

impl Drop for CServer {
    fn drop(&mut self) {
        // SAFETY: from pairing_init_generate, freed once.
        unsafe { pairing_destroy(self.0) };
    }
}

/// `pairing_session_t`.
pub struct CSession<'a> {
    pairing: &'a CServer,
    s: *mut c_void,
}

impl CSession<'_> {
    /// `srp_new_user`: `(salt, B)`, or the C's error code.
    pub fn pin_step1(&mut self, user: &str, pin: &str) -> Result<(Vec<u8>, Vec<u8>), i32> {
        let u = CString::new(user).expect("no NUL");
        let p = CString::new(pin).expect("no NUL");
        let (mut salt, mut ls, mut pk, mut lp) = (std::ptr::null(), 0, std::ptr::null(), 0);
        // SAFETY: valid pointers; salt points into the session, pk is malloc'd.
        let rc = unsafe {
            srp_new_user(
                self.s,
                self.pairing.0,
                u.as_ptr(),
                p.as_ptr(),
                &mut salt,
                &mut ls,
                &mut pk,
                &mut lp,
            )
        };
        if rc != 0 {
            return Err(rc);
        }
        // SAFETY: ls bytes inside the session's srp state.
        let salt = unsafe { std::slice::from_raw_parts(salt as *const u8, ls as usize) }.to_vec();
        Ok((salt, copy_free(pk as *const u8, lp)))
    }

    /// `srp_validate_proof` with a 20-byte proof (patch 0001's length): the
    /// server's 20-byte proof, or `None`.
    pub fn pin_step2(&mut self, a: &[u8], m1: &[u8; 20]) -> Option<[u8; 20]> {
        let mut proof = [0u8; 64];
        proof[..20].copy_from_slice(m1);
        // SAFETY: a valid; proof has room for proof_len = 20.
        let rc = unsafe {
            srp_validate_proof(
                self.s,
                self.pairing.0,
                a.as_ptr(),
                a.len() as c_int,
                proof.as_mut_ptr(),
                20,
                20,
            )
        };
        if rc != 0 {
            return None;
        }
        let mut out = [0u8; 20];
        out.copy_from_slice(&proof[..20]);
        Some(out)
    }

    /// `srp_confirm_pair_setup`: the server's `(epk, tag)`, or `None`.
    pub fn pin_step3(&mut self, epk: &[u8; 32], tag: &[u8; 16]) -> Option<([u8; 32], [u8; 16])> {
        let (mut e, mut t) = (*epk, *tag);
        // SAFETY: 32 and 16 bytes, rewritten in place.
        let rc = unsafe {
            srp_confirm_pair_setup(self.s, self.pairing.0, e.as_mut_ptr(), t.as_mut_ptr())
        };
        (rc > 0).then_some((e, t))
    }

    /// pair-verify step 1: the 96-byte answer.
    pub fn verify_step1(&mut self, x25519: &[u8; 32], ed25519: &[u8; 32]) -> [u8; 96] {
        let mut out = [0u8; 96];
        // SAFETY: 32-byte keys in; 32 and 64 bytes out.
        unsafe {
            assert_eq!(
                pairing_session_handshake(self.s, x25519.as_ptr(), ed25519.as_ptr()),
                0
            );
            assert_eq!(pairing_session_get_public_key(self.s, out.as_mut_ptr()), 0);
            assert_eq!(
                pairing_session_get_signature(self.s, out[32..].as_mut_ptr()),
                0
            );
        }
        out
    }

    /// pair-verify step 2: did the signature verify?
    pub fn verify_step2(&mut self, encrypted_sig: &[u8; 64]) -> bool {
        // SAFETY: 64 bytes in.
        unsafe { pairing_session_finish(self.s, encrypted_sig.as_ptr()) == 0 }
    }

    /// The X25519 shared secret, once step 1 ran.
    pub fn ecdh_secret(&self) -> Option<[u8; 32]> {
        let mut s = [0u8; 32];
        // SAFETY: 32 bytes out.
        (unsafe { pairing_get_ecdh_secret_key(self.s, s.as_mut_ptr()) } == 1).then_some(s)
    }
}

impl Drop for CSession<'_> {
    fn drop(&mut self) {
        // SAFETY: from pairing_session_init, freed once.
        unsafe { pairing_session_destroy(self.s) };
    }
}

/// `mirror_buffer_t`.
pub struct CMirror(*mut c_void);

impl CMirror {
    /// `mirror_buffer_decrypt` of one packet's payload.
    pub fn decrypt(&mut self, payload: &[u8]) -> Vec<u8> {
        let mut input = payload.to_vec();
        let mut out = vec![0u8; payload.len()];
        // SAFETY: input and output of payload.len() bytes; the C writes at
        // most that many (whenever a packet is at least as long as the bytes
        // held back from the one before, which the tests keep to).
        unsafe {
            mirror_buffer_decrypt(
                self.0,
                input.as_mut_ptr(),
                out.as_mut_ptr(),
                payload.len() as c_int,
            )
        };
        out
    }
}

impl Drop for CMirror {
    fn drop(&mut self) {
        // SAFETY: from mirror_buffer_init, freed once.
        unsafe { mirror_buffer_destroy(self.0) };
    }
}
