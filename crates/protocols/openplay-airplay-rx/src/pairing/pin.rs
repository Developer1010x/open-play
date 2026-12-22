//! pair-setup-pin: three requests on one connection (`raop_handler_pairsetup_pin`
//! and `srp_new_user`, `srp_validate_proof`, `srp_confirm_pair_setup` in
//! `lib/pairing.c`), with OpenPlay's patch 0003 rules built in:
//!
//! - step 2 needs step 1, and step 3 is accepted only straight after a step 2
//!   that passed (else the session key would be all zeros and anyone could
//!   make the tag);
//! - a salt or verifier one byte short is drawn again, not failed.
//!
//! The code is any string of digits the caller picks (UxPlay: four digits,
//! `%04u`; that is what an iPhone's AirPlay code field takes).

use aes::Aes128;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::AesGcm;
use rand::RngCore;

use super::srp::{self, SrpError, MAX_USER_LEN, PROOF_LEN, SALT_LEN, VERIFIER_LEN};
use super::{sha512_16, Identity};

/// AES-128-GCM with a 16-byte nonce (`EVP_CTRL_GCM_SET_IVLEN, 16`).
type Gcm = AesGcm<Aes128, U16>;

/// What step 1 sends back.
pub struct Step1Reply {
    pub salt: [u8; SALT_LEN],
    /// `B`, shortest form.
    pub server_public: Vec<u8>,
}

/// What step 3 sends back, and what the device proved.
pub struct Step3Reply {
    /// The device's Ed25519 key: remember it to skip the code next time.
    pub device_key: [u8; 32],
    /// Our Ed25519 key, encrypted for the device.
    pub epk: [u8; 32],
    pub auth_tag: [u8; 16],
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PinError {
    #[error("step out of order")]
    OutOfOrder,
    #[error("bad user name")]
    BadUser,
    #[error("bad client public value")]
    BadPublic,
    #[error("wrong code")]
    WrongCode,
    #[error("authentication tag did not verify")]
    BadTag,
}

enum State {
    Idle,
    /// After step 1.
    Started {
        user: String,
        salt: [u8; SALT_LEN],
        verifier: Vec<u8>,
        private_b: [u8; 32],
    },
    /// After a step 2 that passed: only step 3 may follow.
    Proved {
        session_key: [u8; srp::SESSION_KEY_LEN],
    },
}

/// One connection's pair-setup-pin state.
pub struct PinSetup {
    state: State,
}

impl Default for PinSetup {
    fn default() -> Self {
        Self { state: State::Idle }
    }
}

impl PinSetup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Step 1 (`method` = "pin", `user`): draw salt, verifier and `b` for
    /// this code. Starting again forgets any earlier step.
    pub fn step1(&mut self, user: &str, code: &str) -> Result<Step1Reply, PinError> {
        let mut rng = rand::rngs::OsRng;
        // srp_create_salted_verification_key draws a 128-bit salt; patch 0003
        // draws again while salt or verifier is a byte short.
        for _ in 0..64 {
            let mut salt = [0u8; SALT_LEN];
            rng.fill_bytes(&mut salt);
            let mut b = [0u8; 32];
            rng.fill_bytes(&mut b);
            match self.step1_with(user, code, salt, b) {
                Err(PinError::BadPublic) => continue,
                other => return other,
            }
        }
        Err(PinError::BadPublic)
    }

    /// Step 1 with the random values given (tests). `BadPublic` when the
    /// salt or verifier would be a byte short (the caller draws again).
    pub(crate) fn step1_with(
        &mut self,
        user: &str,
        code: &str,
        salt: [u8; SALT_LEN],
        private_b: [u8; 32],
    ) -> Result<Step1Reply, PinError> {
        self.state = State::Idle;
        // srp_new_user refuses names over SRP_USERNAME_SIZE; the C measures
        // with strlen, so a NUL would cut the name short there: refuse it.
        if user.len() > MAX_USER_LEN || user.contains('\0') {
            return Err(PinError::BadUser);
        }
        if salt[0] == 0 {
            return Err(PinError::BadPublic);
        }
        let verifier = srp::verifier(&salt, user, code.as_bytes());
        if verifier.len() != VERIFIER_LEN {
            return Err(PinError::BadPublic);
        }
        let server_public = srp::server_public(&verifier, &private_b);
        self.state = State::Started {
            user: user.to_owned(),
            salt,
            verifier,
            private_b,
        };
        Ok(Step1Reply {
            salt,
            server_public,
        })
    }

    /// Step 2 (`pk` = A, `proof` = M1). Returns our proof. Any failure ends
    /// the attempt: a new step 1 is needed.
    pub fn step2(
        &mut self,
        client_a: &[u8],
        client_proof: &[u8],
    ) -> Result<[u8; PROOF_LEN], PinError> {
        let State::Started {
            user,
            salt,
            verifier,
            private_b,
        } = std::mem::replace(&mut self.state, State::Idle)
        else {
            return Err(PinError::OutOfOrder);
        };
        let proof: &[u8; PROOF_LEN] = client_proof.try_into().map_err(|_| PinError::WrongCode)?;
        // Bounded before any arithmetic: A is at most len(N) bytes.
        if client_a.len() > srp::group().len + 8 {
            return Err(PinError::BadPublic);
        }
        match srp::verify(&user, &salt, &verifier, &private_b, client_a, proof) {
            Ok(v) => {
                self.state = State::Proved {
                    session_key: v.session_key,
                };
                Ok(v.server_proof)
            }
            Err(SrpError::BadPublic) => Err(PinError::BadPublic),
            Err(SrpError::WrongProof) => Err(PinError::WrongCode),
        }
    }

    /// Step 3 (`epk`, `authTag`): the device's key, encrypted under the
    /// session key; we answer with ours. Only straight after step 2 passed.
    pub fn step3(
        &mut self,
        identity: &Identity,
        epk: &[u8],
        auth_tag: &[u8],
    ) -> Result<Step3Reply, PinError> {
        let State::Proved { session_key } = std::mem::replace(&mut self.state, State::Idle) else {
            return Err(PinError::OutOfOrder);
        };
        let (Ok(epk), Ok(tag)) = (<[u8; 32]>::try_from(epk), <[u8; 16]>::try_from(auth_tag)) else {
            return Err(PinError::BadTag);
        };
        let (key, mut iv) = setup_key_iv(&session_key);
        iv[15] = iv[15].wrapping_add(1);
        let gcm = Gcm::new_from_slice(&key).expect("16-byte key");
        let mut device_key = epk;
        gcm.decrypt_in_place_detached(&iv.into(), &[], &mut device_key, &tag.into())
            .map_err(|_| PinError::BadTag)?;
        iv[15] = iv[15].wrapping_add(1);
        let mut out = identity.public();
        let tag = gcm
            .encrypt_in_place_detached(&iv.into(), &[], &mut out)
            .expect("32 bytes always encrypt");
        Ok(Step3Reply {
            device_key,
            epk: out,
            auth_tag: tag.into(),
        })
    }
}

/// `srp_confirm_pair_setup`'s key and IV, before the IV's last byte is
/// counted up.
pub(crate) fn setup_key_iv(session_key: &[u8]) -> ([u8; 16], [u8; 16]) {
    (
        sha512_16(&[b"Pair-Setup-AES-Key", session_key]),
        sha512_16(&[b"Pair-Setup-AES-IV", session_key]),
    )
}

/// The device's half of step 3, for tests.
#[cfg(any(test, feature = "test-client"))]
pub(crate) fn client_step3(session_key: &[u8], device_key: &[u8; 32]) -> ([u8; 32], [u8; 16]) {
    let (key, mut iv) = setup_key_iv(session_key);
    iv[15] = iv[15].wrapping_add(1);
    let gcm = Gcm::new_from_slice(&key).expect("16-byte key");
    let mut buf = *device_key;
    let tag = gcm
        .encrypt_in_place_detached(&iv.into(), &[], &mut buf)
        .expect("encrypts");
    (buf, tag.into())
}

/// The device reading our step 3 answer, for tests.
#[cfg(test)]
pub(crate) fn client_open_step3(
    session_key: &[u8],
    epk: &[u8; 32],
    tag: &[u8; 16],
) -> Option<[u8; 32]> {
    let (key, mut iv) = setup_key_iv(session_key);
    iv[15] = iv[15].wrapping_add(2);
    let gcm = Gcm::new_from_slice(&key).expect("16-byte key");
    let mut buf = *epk;
    gcm.decrypt_in_place_detached(&iv.into(), &[], &mut buf, &(*tag).into())
        .ok()?;
    Some(buf)
}
