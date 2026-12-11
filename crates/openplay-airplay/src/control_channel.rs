//! The encrypted AirPlay 2 control channel.
//!
//! Once a transient pair-setup completes at M4, the connection no longer speaks
//! plaintext HTTP. The receiver closes it on the next unencrypted byte. From then
//! on, every request and response goes in ChaCha20-Poly1305 frames, keyed from the
//! SRP session key.
//!
//! # Framing
//!
//! Each frame is a 2-byte little-endian plaintext length, then that many bytes
//! of ciphertext, then a 16-byte Poly1305 tag. The length prefix is *also* the
//! AEAD associated data. So if somebody tampers with the length, authentication
//! fails instead of the stream going out of sync.
//!
//! The nonce is a 64-bit little-endian counter, zero-padded to 96 bits. Each
//! direction counts separately, and the counter is never reset as long as the
//! connection is alive.

use anyhow::{anyhow, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use sha2::Sha512;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Maximum plaintext which one frame can carry, as per the 2-byte length prefix.
const MAX_FRAME: usize = 0xFFFF;

/// HKDF salt used by both control-channel keys.
const CONTROL_SALT: &[u8] = b"Control-Salt";
/// Info string for the key with which we encrypt.
const WRITE_INFO: &[u8] = b"Control-Write-Encryption-Key";
/// Info string for the key with which we decrypt.
const READ_INFO: &[u8] = b"Control-Read-Encryption-Key";

/// A `TcpStream` which carries encrypted control-channel frames.
pub struct ControlChannel {
    stream: TcpStream,
    write_cipher: ChaCha20Poly1305,
    read_cipher: ChaCha20Poly1305,
    write_counter: u64,
    read_counter: u64,
}

impl ControlChannel {
    /// Wraps a connection after M4, and derives both direction keys from `K`.
    pub fn new(stream: TcpStream, session_key: &[u8]) -> Result<Self> {
        Ok(Self {
            stream,
            write_cipher: cipher_from(session_key, WRITE_INFO)?,
            read_cipher: cipher_from(session_key, READ_INFO)?,
            write_counter: 0,
            read_counter: 0,
        })
    }

    /// Encrypts one frame and sends it.
    pub async fn send(&mut self, plaintext: &[u8]) -> Result<()> {
        if plaintext.len() > MAX_FRAME {
            return Err(anyhow!(
                "control frame of {} bytes exceeds the {MAX_FRAME}-byte limit",
                plaintext.len()
            ));
        }

        let len = (plaintext.len() as u16).to_le_bytes();
        let sealed = self
            .write_cipher
            .encrypt(
                &nonce_for(self.write_counter),
                Payload {
                    msg: plaintext,
                    aad: &len,
                },
            )
            .map_err(|e| anyhow!("control frame encryption failed: {e}"))?;
        self.write_counter += 1;

        self.stream.write_all(&len).await?;
        self.stream.write_all(&sealed).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Reads one frame and decrypts it.
    pub async fn recv(&mut self) -> Result<Vec<u8>> {
        let mut len_buf = [0u8; 2];
        self.stream
            .read_exact(&mut len_buf)
            .await
            .context("control channel closed while reading a frame length")?;
        let len = u16::from_le_bytes(len_buf) as usize;

        // Ciphertext has the same length as the plaintext, plus the tag.
        let mut sealed = vec![0u8; len + 16];
        self.stream
            .read_exact(&mut sealed)
            .await
            .context("control channel closed mid-frame")?;

        let plaintext = self
            .read_cipher
            .decrypt(
                &nonce_for(self.read_counter),
                Payload {
                    msg: &sealed,
                    aad: &len_buf,
                },
            )
            .map_err(|e| anyhow!("control frame authentication failed: {e}"))?;
        self.read_counter += 1;

        Ok(plaintext)
    }

    /// Sends a request, then keeps reading frames until we have the complete HTTP response.
    pub async fn request(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        self.send(request).await?;

        let mut buf = Vec::new();
        loop {
            buf.extend_from_slice(&self.recv().await?);

            let Some(split) = find_header_end(&buf) else {
                continue;
            };
            let want = content_length(&buf[..split]).unwrap_or(0);
            if buf.len() - split >= want {
                return Ok(buf);
            }
        }
    }
}

/// Derives the key for one direction and builds its cipher.
fn cipher_from(session_key: &[u8], info: &[u8]) -> Result<ChaCha20Poly1305> {
    let hk = Hkdf::<Sha512>::new(Some(CONTROL_SALT), session_key);
    let mut key = [0u8; 32];
    hk.expand(info, &mut key)
        .map_err(|e| anyhow!("control key derivation failed: {e}"))?;
    Ok(ChaCha20Poly1305::new(&key.into()))
}

/// 64-bit little-endian counter, zero-padded to the 96-bit nonce.
fn nonce_for(counter: u64) -> Nonce {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&counter.to_le_bytes());
    *Nonce::from_slice(&nonce)
}

/// Offset just after the blank line which ends the headers.
fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Reads `Content-Length` from a header block.
fn content_length(headers: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(headers);
    text.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
        .and_then(|l| l.split(':').nth(1))
        .and_then(|v| v.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonce_is_a_little_endian_counter_in_the_high_eight_bytes() {
        assert_eq!(nonce_for(0).as_slice(), &[0u8; 12]);
        let n1 = nonce_for(1);
        assert_eq!(&n1.as_slice()[..4], &[0, 0, 0, 0], "leading padding");
        assert_eq!(&n1.as_slice()[4..], &1u64.to_le_bytes());
        assert_eq!(&nonce_for(258).as_slice()[4..], &258u64.to_le_bytes());
    }

    #[test]
    fn the_two_directional_keys_differ() {
        // Same session key but different info strings. If we derive one key for both
        // directions, we would decrypt our own writes and never the peer's.
        let k = [7u8; 64];
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        Hkdf::<Sha512>::new(Some(CONTROL_SALT), &k)
            .expand(WRITE_INFO, &mut a)
            .unwrap();
        Hkdf::<Sha512>::new(Some(CONTROL_SALT), &k)
            .expand(READ_INFO, &mut b)
            .unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn header_end_and_content_length_parse() {
        let msg = b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\nbody";
        let split = find_header_end(msg).unwrap();
        assert_eq!(&msg[split..], b"body");
        assert_eq!(content_length(&msg[..split]), Some(42));
    }

    #[test]
    fn content_length_is_case_insensitive_and_optional() {
        let lower = b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\n";
        let split = find_header_end(lower).unwrap();
        assert_eq!(content_length(&lower[..split]), Some(7));

        let none = b"HTTP/1.1 200 OK\r\nServer: AirTunes\r\n\r\n";
        let split = find_header_end(none).unwrap();
        assert_eq!(content_length(&none[..split]), None);
    }
}
