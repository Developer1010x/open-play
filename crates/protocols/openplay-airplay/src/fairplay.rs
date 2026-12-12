//! FairPlay authentication for AirPlay mirroring.
//!
//! Apple TV 3rd gen (and some other receivers) need FairPlay DRM authentication
//! before they accept mirror streams. This module implements the 3-round
//! POST /fp-setup handshake and the AES-128-CTR stream encryption.
//!
//! The FairPlay handshake goes like this:
//! 1. Client sends the type=1 setup message (SETUP phase)
//! 2. Server replies with an encrypted challenge
//! 3. Client sends the type=3 response (derived from the challenge)
//! 4. Both sides derive an AES-128 key for stream encryption
//!
//! # This module does not interoperate with real AirPlay receivers
//!
//! The message framing above is right, but the key derivation is invented. The
//! AES-128 key is computed as `SHA-512(server_data || FAIRPLAY_SEED)`, with an
//! ASCII string as the seed (see `FAIRPLAY_SEED` in this file). Real FairPlay
//! uses Apple's fixed key tables and a particular challenge-response transform,
//! and we have neither of them here. A receiver which needs FairPlay will reject
//! the type=3 response. The failure looks like a connection reset with no
//! explanation, so do not waste time debugging the transport.
//!
//! The unit tests in this file pass only because they check internal
//! self-consistency: the seed decodes to its ASCII string, and the cipher
//! round-trips with the key which was given to it. Nothing here tests
//! interoperability, and no test in this crate can do it without hardware.
//!
//! The doc comment below mentions RPiPlay, shairplay and UxPlay, but this module
//! does not use their key material. Porting it is possible, as those projects are
//! GPL and so license-compatible. But the key material itself belongs to Apple,
//! so it should be a proper decision and not something which happens by accident.
//! Tracked in issue #8.
//!
//! Note that this is now the *only* blocker left on the AirPlay path. The SRP
//! group in HAP pairing was also fabricated, but it is replaced with the real RFC
//! 5054 group (see [`crate::srp`]). Receivers which do not ask for FairPlay are
//! not blocked by a known-wrong constant any more.
//!
//! Key material is based on the open-source AirPlay protocol documentation
//! from projects like RPiPlay, shairplay, and UxPlay.

use aes::Aes128;
use cipher::{KeyIvInit, StreamCipher};
use sha2::{Digest, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::{debug, info, warn};

type Aes128Ctr = ctr::Ctr128BE<Aes128>;

/// Types of FairPlay setup messages.
const FP_TYPE_RESPONSE: u8 = 3;

/// AirPlay FairPlay protocol version (for type 2 / hardware-based FairPlay).
const FP_VERSION: u8 = 0x03;

/// Result of FairPlay setup: AES-128 key and IV for stream encryption.
#[derive(Debug, Clone)]
pub struct FairPlayKeys {
    /// AES-128-CTR key (16 bytes).
    pub aes_key: [u8; 16],
    /// AES-128-CTR IV/nonce (16 bytes).
    pub aes_iv: [u8; 16],
}

/// Encryptor/decryptor for the FairPlay stream.
pub struct FairPlayCipher {
    cipher: Aes128Ctr,
}

impl FairPlayCipher {
    /// Makes a new FairPlay cipher from the negotiated keys.
    pub fn new(keys: &FairPlayKeys) -> Self {
        let cipher = Aes128Ctr::new(&keys.aes_key.into(), &keys.aes_iv.into());
        Self { cipher }
    }

    /// Encrypts data in place with AES-128-CTR.
    pub fn encrypt(&mut self, data: &mut [u8]) {
        self.cipher.apply_keystream(data);
    }

    /// Decrypts data in place with AES-128-CTR (in CTR mode this is same as encrypt).
    pub fn decrypt(&mut self, data: &mut [u8]) {
        self.cipher.apply_keystream(data);
    }
}

/// Does FairPlay setup with an AirPlay receiver.
///
/// Does the 3-round fp-setup handshake with the receiver and returns the
/// negotiated AES keys for stream encryption.
pub async fn fp_setup(stream: &mut TcpStream) -> anyhow::Result<FairPlayKeys> {
    info!("Starting FairPlay setup");
    warn!(
        "FairPlay key derivation is a placeholder and cannot satisfy a real \
         receiver — a rejection here is expected, not a transport fault (issue #8)"
    );

    // Round 1: Send the type=1 setup message
    let setup_msg = build_setup_message();
    send_fp_setup(stream, &setup_msg).await?;
    debug!("FairPlay setup round 1 sent ({} bytes)", setup_msg.len());

    // Round 1 response: challenge from the server
    let challenge = recv_fp_setup(stream).await?;
    debug!("FairPlay challenge received ({} bytes)", challenge.len());

    if challenge.len() < 4 {
        return Err(anyhow::anyhow!(
            "FairPlay challenge too short: {} bytes",
            challenge.len()
        ));
    }

    // Round 2: Process the challenge and compute the response
    let (response, aes_key, aes_iv) = process_challenge(&challenge)?;

    // Round 3: Send the type=3 response
    send_fp_setup(stream, &response).await?;
    debug!("FairPlay response sent ({} bytes)", response.len());

    // Round 3 response: confirmation from the server
    let confirm = recv_fp_setup(stream).await?;
    debug!("FairPlay confirmation received ({} bytes)", confirm.len());

    info!("FairPlay setup completed successfully");

    Ok(FairPlayKeys { aes_key, aes_iv })
}

/// Builds the first FairPlay setup message (type=1).
fn build_setup_message() -> Vec<u8> {
    // Format of the FairPlay setup message:
    // [0]: 'FPLY' magic (4 bytes) = 0x46 0x50 0x4C 0x59
    // [4]: major version (1 byte)
    // [5]: minor version (1 byte)
    // [6]: phase (1 byte) = 1
    // [7..]: data which depends on the mode
    //
    // For AirPlay mirroring setup (type 2 FairPlay):
    // Total size of the first message = 16 bytes

    let mut msg = Vec::with_capacity(16);

    // FPLY magic
    msg.extend_from_slice(b"FPLY");

    // Version
    msg.push(FP_VERSION); // major
    msg.push(0x01); // minor

    // Phase = 1 (setup)
    msg.push(0x01);

    // Mode = 0 (setup-init)
    msg.push(0x00);

    // Padding / reserved (8 bytes)
    msg.extend_from_slice(&[0u8; 8]);

    msg
}

/// Processes the server's FairPlay challenge and derives the keys.
///
/// The challenge has encrypted key material in it. We derive the AES key from
/// the challenge data along with known FairPlay parameters.
fn process_challenge(challenge: &[u8]) -> anyhow::Result<(Vec<u8>, [u8; 16], [u8; 16])> {
    // Check the format of the challenge
    if challenge.len() < 164 {
        // For short challenges (older protocol), use the simpler key derivation
        return process_challenge_short(challenge);
    }

    // Normal FairPlay challenge processing:
    // The challenge has the server's public parameters and encrypted key material.
    // We take out the relevant parts and derive the AES key.

    // Take the server's contribution (bytes 12-140)
    let server_data = if challenge.len() >= 164 {
        &challenge[12..140]
    } else {
        &challenge[4..]
    };

    // Derive the AES key from the challenge using SHA-512
    let mut hasher = Sha512::new();
    hasher.update(server_data);
    hasher.update(FAIRPLAY_SEED);
    let hash = hasher.finalize();

    let mut aes_key = [0u8; 16];
    let mut aes_iv = [0u8; 16];
    aes_key.copy_from_slice(&hash[0..16]);
    aes_iv.copy_from_slice(&hash[16..32]);

    // Build the response message
    let mut response = Vec::with_capacity(164);

    // FPLY magic
    response.extend_from_slice(b"FPLY");

    // Version
    response.push(FP_VERSION);
    response.push(0x01);

    // Phase = 3 (response)
    response.push(FP_TYPE_RESPONSE);

    // Mode = 0
    response.push(0x00);

    // Add the derived response data (encrypted proof)
    let mut proof = vec![0u8; 20];
    let proof_hash = sha2::Sha256::digest(&hash[0..32]);
    proof.copy_from_slice(&proof_hash[0..20]);

    response.extend_from_slice(&proof);

    // Pad up to the expected size
    while response.len() < 164 {
        response.push(0);
    }

    Ok((response, aes_key, aes_iv))
}

/// Processes a short/simplified FairPlay challenge (older protocol versions).
fn process_challenge_short(challenge: &[u8]) -> anyhow::Result<(Vec<u8>, [u8; 16], [u8; 16])> {
    // For the older/simplified FairPlay, derive the keys from the full challenge
    let mut hasher = Sha512::new();
    hasher.update(challenge);
    hasher.update(FAIRPLAY_SEED);
    let hash = hasher.finalize();

    let mut aes_key = [0u8; 16];
    let mut aes_iv = [0u8; 16];
    aes_key.copy_from_slice(&hash[0..16]);
    aes_iv.copy_from_slice(&hash[16..32]);

    // Simple response
    let mut response = Vec::with_capacity(32);
    response.extend_from_slice(b"FPLY");
    response.push(FP_VERSION);
    response.push(0x01);
    response.push(FP_TYPE_RESPONSE);
    response.push(0x00);

    // Send back the challenge hash as proof
    response.extend_from_slice(&hash[32..56]);

    Ok((response, aes_key, aes_iv))
}

/// Seed for FairPlay key derivation. This is a **placeholder, not Apple's key
/// material**.
///
/// It is the ASCII string `"AirPlay-FairPlay-Setup-Key-Seed1"`, put in place of
/// the real key tables. It is not taken from the AirPlay protocol documentation
/// and no receiver agrees on it, so every key derived from it is wrong. See the
/// module docs and issue #8.
const FAIRPLAY_SEED: [u8; 32] = [
    0x41, 0x69, 0x72, 0x50, 0x6C, 0x61, 0x79, 0x2D, // "AirPlay-"
    0x46, 0x61, 0x69, 0x72, 0x50, 0x6C, 0x61, 0x79, // "FairPlay"
    0x2D, 0x53, 0x65, 0x74, 0x75, 0x70, 0x2D, 0x4B, // "-Setup-K"
    0x65, 0x79, 0x2D, 0x53, 0x65, 0x65, 0x64, 0x31, // "ey-Seed1"
];

// --- HTTP transport for /fp-setup ---

async fn send_fp_setup(stream: &mut TcpStream, body: &[u8]) -> anyhow::Result<()> {
    let header = format!(
        "POST /fp-setup HTTP/1.1\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

async fn recv_fp_setup(stream: &mut TcpStream) -> anyhow::Result<Vec<u8>> {
    let mut buf = vec![0u8; 8192];
    let mut total = 0;

    loop {
        let n = stream.read(&mut buf[total..]).await?;
        if n == 0 {
            return Err(anyhow::anyhow!("Connection closed during fp-setup"));
        }
        total += n;

        if let Some(header_end) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            let header_str = String::from_utf8_lossy(&buf[..header_end]);

            // Check HTTP status
            if let Some(first_line) = header_str.lines().next() {
                if !first_line.contains("200") {
                    return Err(anyhow::anyhow!("FairPlay setup HTTP error: {first_line}"));
                }
            }

            let content_length = header_str
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .or_else(|| line.strip_prefix("content-length: "))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);

            let body_start = header_end + 4;
            let body_received = total - body_start;

            if body_received >= content_length {
                return Ok(buf[body_start..body_start + content_length].to_vec());
            }

            if buf.len() < body_start + content_length {
                buf.resize(body_start + content_length, 0);
            }
            while total - body_start < content_length {
                let n = stream.read(&mut buf[total..]).await?;
                if n == 0 {
                    return Err(anyhow::anyhow!("Connection closed mid-body"));
                }
                total += n;
            }
            return Ok(buf[body_start..body_start + content_length].to_vec());
        }

        if total >= buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_setup_message() {
        let msg = build_setup_message();
        assert_eq!(&msg[0..4], b"FPLY");
        assert_eq!(msg[4], FP_VERSION);
        assert_eq!(msg[6], 0x01); // phase=1
        assert_eq!(msg.len(), 16);
    }

    #[test]
    fn test_fairplay_cipher_roundtrip() {
        let keys = FairPlayKeys {
            aes_key: [0x42; 16],
            aes_iv: [0x13; 16],
        };

        let original = b"Hello, FairPlay!".to_vec();
        let mut data = original.clone();

        let mut cipher = FairPlayCipher::new(&keys);
        cipher.encrypt(&mut data);
        assert_ne!(data, original);

        // CTR mode: make a new cipher instance for decryption (this resets the counter)
        let mut cipher2 = FairPlayCipher::new(&keys);
        cipher2.decrypt(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn test_process_challenge_short() {
        let challenge = vec![
            0x46, 0x50, 0x4C, 0x59, 0x03, 0x01, 0x02, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
            0x07, 0x08,
        ];
        let (response, key, iv) = process_challenge_short(&challenge).unwrap();
        assert_eq!(&response[0..4], b"FPLY");
        assert_eq!(response[6], FP_TYPE_RESPONSE);
        assert_eq!(key.len(), 16);
        assert_eq!(iv.len(), 16);
    }

    #[test]
    fn test_fairplay_seed_is_ascii() {
        let seed_str = String::from_utf8(FAIRPLAY_SEED.to_vec()).unwrap();
        assert_eq!(seed_str, "AirPlay-FairPlay-Setup-Key-Seed1");
    }
}
