//! Test-only: UxPlay's own C, so `openplay-airplay-rx` can be compared with it.
//!
//! UxPlay 1.73.7 (`third_party/uxplay/`, GPL-3.0; `lib/` LGPL-2.1+; PlayFair
//! GPL), compiled unmodified by `build.rs`. Every function here calls the C
//! and copies the result out; nothing is reimplemented. [`playfair`] returns
//! `None` where the C is not built (Windows), so a test can say it skipped.
//!
//! Never a dependency of a program: only of `openplay-airplay-rx`'s tests.

#[cfg(uxplay_c)]
mod ffi {
    use std::ffi::{c_char, c_int, c_void};

    extern "C" {
        pub fn garble(b0: *mut u8, b1: *mut u8, b2: *mut u8, b3: *mut u8, b4: *mut u8);
        pub fn modified_md5(block_in: *mut u8, key_in: *mut u8, key_out: *mut u8);
        pub fn sap_hash(block_in: *mut u8, key_out: *mut u8);
        pub fn generate_key_schedule(key_material: *mut u8, key_schedule: *mut [u32; 4]);
        pub fn cycle(block: *mut u8, key_schedule: *mut [u32; 4]);
        #[link_name = "decryptMessage"]
        pub fn decrypt_message(message_in: *mut u8, decrypted: *mut u8);
        pub fn generate_session_key(old_sap: *mut u8, message_in: *mut u8, session_key: *mut u8);
        pub fn playfair_decrypt(message3: *mut u8, cipher_text: *mut u8, key_out: *mut u8);

        pub fn fairplay_init(logger: *mut c_void) -> *mut c_void;
        pub fn fairplay_setup(fp: *mut c_void, req: *const u8, res: *mut u8) -> c_int;
        pub fn fairplay_handshake(fp: *mut c_void, req: *const u8, res: *mut u8) -> c_int;
        pub fn fairplay_decrypt(fp: *mut c_void, input: *const u8, output: *mut u8) -> c_int;
        pub fn fairplay_destroy(fp: *mut c_void);

        pub fn uxref_table(name: *const c_char, bytes: *mut usize, elem: *mut usize) -> *const u8;
    }
}

#[cfg(uxplay_openssl)]
mod crypto;
#[cfg(not(uxplay_openssl))]
#[path = "crypto_stub.rs"]
mod crypto;
pub use crypto::{CMirror, CServer, CSession, Crypto};

/// `B`, the session key `K`, and the server's proof if the client's matched.
pub type SrpRun = (Vec<u8>, Vec<u8>, Option<[u8; 20]>);

/// UxPlay's pairing and mirror-stream C, or `None` where OpenSSL's headers
/// were not found (or on Windows).
pub fn crypto() -> Option<Crypto> {
    #[cfg(uxplay_openssl)]
    {
        Some(crypto::get())
    }
    #[cfg(not(uxplay_openssl))]
    {
        missing("pairing and mirror C (OpenSSL headers not found by pkg-config)")
    }
}

/// With `UXPLAY_REF_REQUIRED=1` (set by CI's Linux test job) a comparison
/// with the C must not be skipped: panic instead of returning `None`, so a
/// runner without OpenSSL fails rather than passing on Rust round trips.
#[cfg(any(not(uxplay_c), not(uxplay_openssl)))]
fn missing<T>(what: &str) -> Option<T> {
    if std::env::var_os("UXPLAY_REF_REQUIRED").is_some_and(|v| v == "1") {
        panic!("UXPLAY_REF_REQUIRED=1 but uxplay-ref was built without UxPlay's {what}");
    }
    None
}

/// Handle to the compiled C. Only obtainable where it was built: elsewhere
/// it holds a type with no values, so the stubs below can never run.
#[derive(Clone, Copy, Debug)]
pub struct Playfair(Token);

#[cfg(uxplay_c)]
type Token = ();
#[cfg(not(uxplay_c))]
#[derive(Clone, Copy, Debug)]
enum Token {}

/// The C, or `None` where it is not built (Windows).
pub fn playfair() -> Option<Playfair> {
    #[cfg(uxplay_c)]
    {
        Some(Playfair(()))
    }
    #[cfg(not(uxplay_c))]
    {
        missing("PlayFair C (not built on this platform)")
    }
}

/// A table as the C compiler laid it out.
#[derive(Debug, Clone)]
pub struct CTable {
    /// Every byte of the array, `sizeof(array)` of them, in memory order.
    pub bytes: Vec<u8>,
    /// `sizeof(*array)`: one element, or one row of a two-dimensional array.
    pub elem: usize,
}

#[cfg(uxplay_c)]
impl Playfair {
    /// A table by its C name (`table_s1`, `default_sap`, `reply_message`, ...).
    pub fn table(self, name: &str) -> Option<CTable> {
        let cname = std::ffi::CString::new(name).ok()?;
        let mut bytes = 0usize;
        let mut elem = 0usize;
        // SAFETY: uxref_table returns the address of a static array of `bytes`
        // bytes, or NULL; it only reads the NUL-terminated name.
        let ptr = unsafe { ffi::uxref_table(cname.as_ptr(), &mut bytes, &mut elem) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` points at a static array of exactly `bytes` bytes.
        let slice = unsafe { std::slice::from_raw_parts(ptr, bytes) };
        Some(CTable {
            bytes: slice.to_vec(),
            elem,
        })
    }

    /// `garble` in `hand_garble.c`, on copies of the five buffers.
    pub fn garble(
        self,
        b0: &mut [u8; 20],
        b1: &mut [u8; 210],
        b2: &mut [u8; 35],
        b3: &mut [u8; 132],
        b4: &mut [u8; 21],
    ) {
        // SAFETY: the C indexes b0 < 20, b1 < 210, b2 < 35, b3 <= 128, b4 < 21
        // (every index is taken modulo the buffer's size or is a constant).
        unsafe {
            ffi::garble(
                b0.as_mut_ptr(),
                b1.as_mut_ptr(),
                b2.as_mut_ptr(),
                b3.as_mut_ptr(),
                b4.as_mut_ptr(),
            )
        }
    }

    /// `modified_md5` in `modified_md5.c`.
    pub fn modified_md5(self, block: &[u8; 64], key: &[u8; 16]) -> [u8; 16] {
        let mut b = *block;
        let mut k = *key;
        let mut out = [0u8; 16];
        // SAFETY: 64-byte block, 16-byte key in and out, as the C expects.
        unsafe { ffi::modified_md5(b.as_mut_ptr(), k.as_mut_ptr(), out.as_mut_ptr()) };
        out
    }

    /// `sap_hash` in `sap_hash.c`.
    pub fn sap_hash(self, block: &[u8; 64]) -> [u8; 16] {
        let mut b = *block;
        let mut out = [0u8; 16];
        // SAFETY: 64-byte block in, 16 bytes out.
        unsafe { ffi::sap_hash(b.as_mut_ptr(), out.as_mut_ptr()) };
        out
    }

    /// `generate_key_schedule` in `omg_hax.c`.
    pub fn generate_key_schedule(self, key_material: &[u8; 16]) -> [[u32; 4]; 11] {
        let mut km = *key_material;
        let mut ks = [[0u32; 4]; 11];
        // SAFETY: 16 bytes in, uint32_t[11][4] out.
        unsafe { ffi::generate_key_schedule(km.as_mut_ptr(), ks.as_mut_ptr()) };
        ks
    }

    /// `cycle` in `omg_hax.c`, in place.
    pub fn cycle(self, block: &mut [u8; 16], key_schedule: &[[u32; 4]; 11]) {
        let mut ks = *key_schedule;
        // SAFETY: a 16-byte block and uint32_t[11][4].
        unsafe { ffi::cycle(block.as_mut_ptr(), ks.as_mut_ptr()) };
    }

    /// `decryptMessage` in `omg_hax.c`. `message[12]` (the mode) must be 0..=3:
    /// the C indexes `message_key[mode]` without a check.
    pub fn decrypt_message(self, message: &[u8; 164]) -> [u8; 128] {
        assert!(message[12] <= 3, "the C reads out of bounds for mode > 3");
        let mut m = *message;
        let mut out = [0u8; 128];
        // SAFETY: mode checked above; the C reads at most 0x90 bytes, writes 128.
        unsafe { ffi::decrypt_message(m.as_mut_ptr(), out.as_mut_ptr()) };
        out
    }

    /// `generate_session_key` in `omg_hax.c`; `message[12]` must be 0..=3.
    pub fn generate_session_key(self, old_sap: &[u8], message: &[u8; 164]) -> [u8; 16] {
        assert!(old_sap.len() >= 0x100);
        assert!(message[12] <= 3, "the C reads out of bounds for mode > 3");
        let mut s = old_sap.to_vec();
        let mut m = *message;
        let mut out = [0u8; 16];
        // SAFETY: old_sap has at least 0x100 bytes; mode checked above.
        unsafe { ffi::generate_session_key(s.as_mut_ptr(), m.as_mut_ptr(), out.as_mut_ptr()) };
        out
    }

    /// `playfair_decrypt` in `playfair.c`; `message3[12]` must be 0..=3.
    pub fn playfair_decrypt(self, message3: &[u8; 164], cipher: &[u8; 72]) -> [u8; 16] {
        assert!(message3[12] <= 3, "the C reads out of bounds for mode > 3");
        let mut m = *message3;
        let mut c = *cipher;
        let mut out = [0u8; 16];
        // SAFETY: 164-byte message (mode checked), 72-byte cipher, 16 bytes out.
        unsafe { ffi::playfair_decrypt(m.as_mut_ptr(), c.as_mut_ptr(), out.as_mut_ptr()) };
        out
    }

    /// One `fairplay_t` through `fairplay_setup`, `fairplay_handshake` and
    /// `fairplay_decrypt` (`fairplay_playfair.c`). Each step's return code and
    /// output, `None` for a step not run because an earlier one failed.
    pub fn fairplay_session(
        self,
        setup: &[u8; 16],
        handshake: &[u8; 164],
        ekey: &[u8; 72],
    ) -> FairPlayRun {
        assert!(setup[14] <= 3, "the C reads out of bounds for mode > 3");
        assert!(handshake[12] <= 3, "the C reads out of bounds for mode > 3");
        // SAFETY: fairplay_init only stores the (unused) logger pointer.
        let fp = unsafe { ffi::fairplay_init(std::ptr::null_mut()) };
        assert!(!fp.is_null());
        let mut run = FairPlayRun::default();
        let mut res = [0u8; 142];
        // SAFETY: 16 bytes in, 142 out; mode checked above.
        let rc = unsafe { ffi::fairplay_setup(fp, setup.as_ptr(), res.as_mut_ptr()) };
        run.setup = (rc, res);
        let mut hs = [0u8; 32];
        // SAFETY: 164 bytes in, 32 out.
        let rc = unsafe { ffi::fairplay_handshake(fp, handshake.as_ptr(), hs.as_mut_ptr()) };
        run.handshake = (rc, hs);
        let mut key = [0u8; 16];
        // SAFETY: 72 bytes in, 16 out; the stored message's mode was checked.
        let rc = unsafe { ffi::fairplay_decrypt(fp, ekey.as_ptr(), key.as_mut_ptr()) };
        run.decrypt = (rc, key);
        // SAFETY: fp came from fairplay_init and is freed once.
        unsafe { ffi::fairplay_destroy(fp) };
        run
    }
}

/// Where the C is not built, `Playfair` cannot be made (`Token` has no
/// values), so these only keep callers compiling.
#[cfg(not(uxplay_c))]
#[allow(unused_variables)]
impl Playfair {
    pub fn table(self, name: &str) -> Option<CTable> {
        match self.0 {}
    }

    pub fn garble(
        self,
        b0: &mut [u8; 20],
        b1: &mut [u8; 210],
        b2: &mut [u8; 35],
        b3: &mut [u8; 132],
        b4: &mut [u8; 21],
    ) {
        match self.0 {}
    }

    pub fn modified_md5(self, block: &[u8; 64], key: &[u8; 16]) -> [u8; 16] {
        match self.0 {}
    }

    pub fn sap_hash(self, block: &[u8; 64]) -> [u8; 16] {
        match self.0 {}
    }

    pub fn generate_key_schedule(self, key_material: &[u8; 16]) -> [[u32; 4]; 11] {
        match self.0 {}
    }

    pub fn cycle(self, block: &mut [u8; 16], key_schedule: &[[u32; 4]; 11]) {
        match self.0 {}
    }

    pub fn decrypt_message(self, message: &[u8; 164]) -> [u8; 128] {
        match self.0 {}
    }

    pub fn generate_session_key(self, old_sap: &[u8], message: &[u8; 164]) -> [u8; 16] {
        match self.0 {}
    }

    pub fn playfair_decrypt(self, message3: &[u8; 164], cipher: &[u8; 72]) -> [u8; 16] {
        match self.0 {}
    }

    pub fn fairplay_session(
        self,
        setup: &[u8; 16],
        handshake: &[u8; 164],
        ekey: &[u8; 72],
    ) -> FairPlayRun {
        match self.0 {}
    }
}

/// Return codes and outputs of one C FairPlay session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FairPlayRun {
    pub setup: (i32, [u8; 142]),
    pub handshake: (i32, [u8; 32]),
    pub decrypt: (i32, [u8; 16]),
}

impl Default for FairPlayRun {
    fn default() -> Self {
        Self {
            setup: (0, [0; 142]),
            handshake: (0, [0; 32]),
            decrypt: (0, [0; 16]),
        }
    }
}
