//! FairPlay, receiver side: the `fp-setup` handshake and the stream key.
//!
//! A port of UxPlay 1.73.7's `lib/fairplay_playfair.c` (ShairPlay, LGPL-2.1+)
//! and `lib/playfair/` (PlayFair by EstebanKubata, GPL), by the maintainer
//! decision of 22 December 2026 in `docs/crypto.md`. Every table comes from the
//! C by `scripts/gen-playfair-tables`, and every function is compared byte for
//! byte with the C in this module's tests (`tools/uxplay-ref`). Do not edit a
//! value here by hand: that is how the sender's invented `fairplay.rs` came to
//! be.
//!
//! Where the C trusts its input, this port checks it: a mode byte above 3
//! (which the C uses to index a 4-row table) and a version byte other than 3
//! are refused, and the lengths are fixed by the types.

mod garble;
mod md5;
mod omg_hax;
mod sap_hash;
#[rustfmt::skip]
mod tables;

#[cfg(test)]
mod tests;

use thiserror::Error;

/// Length of the first `fp-setup` request.
pub const SETUP_REQUEST_LEN: usize = 16;
/// Length of the reply to the first `fp-setup`.
pub const SETUP_REPLY_LEN: usize = 142;
/// Length of the second `fp-setup` request.
pub const HANDSHAKE_REQUEST_LEN: usize = 164;
/// Length of the reply to the second `fp-setup`.
pub const HANDSHAKE_REPLY_LEN: usize = 32;
/// Length of the `ekey` in SETUP.
pub const EKEY_LEN: usize = 72;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FairPlayError {
    #[error("unsupported FairPlay version")]
    Version,
    #[error("unsupported FairPlay mode")]
    Mode,
    #[error("FairPlay key requested before the handshake")]
    NoHandshake,
}

/// One connection's FairPlay state (`fairplay_t`).
#[derive(Default)]
pub struct FairPlay {
    /// The second `fp-setup` message, once received (`keymsg`).
    keymsg: Option<Box<[u8; HANDSHAKE_REQUEST_LEN]>>,
}

impl std::fmt::Debug for FairPlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FairPlay")
            .field("handshake", &self.keymsg.is_some())
            .finish()
    }
}

impl FairPlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// `fairplay_setup`: the reply to the first `fp-setup` (16 bytes in).
    pub fn setup(
        &mut self,
        req: &[u8; SETUP_REQUEST_LEN],
    ) -> Result<[u8; SETUP_REPLY_LEN], FairPlayError> {
        if req[4] != 0x03 {
            return Err(FairPlayError::Version);
        }
        let mode = req[14] as usize;
        let reply = tables::REPLY_MESSAGE.get(mode).ok_or(FairPlayError::Mode)?;
        self.keymsg = None;
        Ok(*reply)
    }

    /// `fairplay_handshake`: keeps the 164-byte message and answers it.
    pub fn handshake(
        &mut self,
        req: &[u8; HANDSHAKE_REQUEST_LEN],
    ) -> Result<[u8; HANDSHAKE_REPLY_LEN], FairPlayError> {
        if req[4] != 0x03 {
            return Err(FairPlayError::Version);
        }
        // The C keeps any mode here and reads out of bounds at decrypt time.
        if req[12] > 3 {
            return Err(FairPlayError::Mode);
        }
        self.keymsg = Some(Box::new(*req));
        let mut res = [0u8; HANDSHAKE_REPLY_LEN];
        res[..12].copy_from_slice(&tables::FP_HEADER);
        res[12..].copy_from_slice(&req[144..164]);
        Ok(res)
    }

    /// `fairplay_decrypt`: the 16-byte AES key from SETUP's 72-byte `ekey`.
    pub fn decrypt(&self, ekey: &[u8; EKEY_LEN]) -> Result<[u8; 16], FairPlayError> {
        let msg = self.keymsg.as_ref().ok_or(FairPlayError::NoHandshake)?;
        omg_hax::playfair_decrypt(msg, ekey).ok_or(FairPlayError::Mode)
    }
}
