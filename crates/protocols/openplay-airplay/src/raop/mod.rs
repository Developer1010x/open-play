//! AirPlay audio: classic RAOP ("AirTunes v2") over RTSP, sender side.
//!
//! This sends this computer's sound to an AirPlay receiver: RTSP control on the
//! receiver's RAOP port, then ALAC audio in RTP over UDP, with sync packets on
//! the control port and answers to the receiver's timing queries.
//!
//! **Not tested against real AirPlay hardware.** Everything here is checked
//! against the sources below and against the in-process fake receiver in
//! `tests.rs`, nothing more.
//!
//! # What it does not do
//!
//! - **FairPlay** (`et=3`, `et=5`) and **MFi-SAP** (`et=4` alone) are refused.
//!   `fairplay.rs` is not used here and must not be.
//! - **Passwords** (`pw=true`, RTSP Digest) and **device verification** /
//!   pairing (`sf` bit 9) are refused before connecting.
//! - **Retransmit requests** (payload type 85 on the control port) are read and
//!   ignored. A lost packet is a short gap in the sound.
//! - The `Apple-Response` to our `Apple-Challenge` is not checked.
//!
//! # Sources
//!
//! Every wire detail is taken from one of these. Where they disagree, the
//! comment at that spot says so and says which one we follow.
//!
//! - **[nto]** "Unofficial AirPlay Protocol Specification", section 5 (Audio),
//!   5.5 (AirPort Express Authentication), 2.1 (the `_raop._tcp` TXT record).
//!   <https://nto.github.io/AirPlay.html>
//! - **[owntone]** OwnTone server, `src/outputs/raop.c` and
//!   `src/outputs/rtp_common.c`. <https://github.com/owntone/owntone-server>
//! - **[libraop]** philippe44/libraop, `src/raop_client.c`, `src/raop_client.h`.
//!   <https://github.com/philippe44/libraop>
//! - **[alac]** Apple's open source ALAC codec, `codec/ALACEncoder.cpp`
//!   (`EncodeStereoEscape`) and `codec/ALACBitUtilities.h` (element ids).
//!   <https://github.com/macosforge/alac>
//! - **[RFC 8017]** PKCS #1 v2.2, section 7.1.1 (RSAES-OAEP encryption).
//!
//! [nto]: self
//! [owntone]: self
//! [libraop]: self
//! [alac]: self

pub mod alac;
pub mod crypto;
pub mod receiver_txt;
pub mod rtp;
pub mod rtsp;
pub mod sdp;
mod session;
pub mod volume;

#[cfg(test)]
mod tests;

pub use session::{RaopConfig, RaopEncryption, RaopSession};

/// Sample rate. [nto] TXT `sr=44100`, [owntone] `RAOP_QUALITY_SAMPLE_RATE_DEFAULT`.
///
/// [nto]: self
/// [owntone]: self
pub const SAMPLE_RATE: u32 = 44_100;

/// Channels. [nto] TXT `ch=2`.
///
/// [nto]: self
pub const CHANNELS: u32 = 2;

/// Bits per sample. [nto] TXT `ss=16`.
///
/// [nto]: self
pub const BITS_PER_SAMPLE: u32 = 16;

/// Frames (one sample per channel) in one RTP packet. [owntone]
/// `RAOP_SAMPLES_PER_PACKET`, [libraop] `DEFAULT_FRAMES_PER_CHUNK`, and the
/// first field of `a=fmtp` in [nto]'s iTunes ANNOUNCE.
///
/// [owntone]: self
/// [libraop]: self
/// [nto]: self
pub const FRAMES_PER_PACKET: u32 = 352;

/// Bytes in one frame of interleaved S16 stereo.
pub const BYTES_PER_FRAME: usize = (CHANNELS * BITS_PER_SAMPLE / 8) as usize;

/// PCM bytes that make one RTP packet.
pub const PCM_BYTES_PER_PACKET: usize = FRAMES_PER_PACKET as usize * BYTES_PER_FRAME;

/// Smallest latency we tell the receiver, in frames. [libraop]
/// `RAOP_LATENCY_MIN`; [nto] shows iOS sending `a=min-latency:11025`. The
/// receiver's `Audio-Latency` reply to RECORD raises it, never lowers it, as in
/// [libraop] `raopcl_connect`.
///
/// [libraop]: self
/// [nto]: self
pub const MIN_LATENCY_FRAMES: u32 = 11_025;
