//! Manages the self-signed certificate which secures OpenPlay connections.
//!
//! [`CertificateManager`] generates, saves, loads and fingerprints a
//! self-signed ECDSA P-256 certificate and key.
//!
//! This certificate is the receiver's identity on the WebRTC signaling
//! connection. The approval code exchange is in [`pairing`].
//! See `docs/crypto.md`.

mod certs;
pub mod pairing;
mod tls;

pub use certs::CertificateManager;
pub use tls::{client_config_pinned, client_config_unpinned, SeenFingerprint};

/// Re-exported so that callers can name the return type of `client_config_pinned`.
///
/// Otherwise a caller can hold the `Arc<ClientConfig>` but cannot write a
/// function which takes it, and the connection logic has to stay inline at the
/// one call site.
pub use rustls::ClientConfig;

use sha2::{Digest, Sha256};

/// Gives the SHA-256 fingerprint of DER-encoded certificate bytes, as a
/// colon-separated hex string like "A3:B2:C1:...".
pub fn certificate_fingerprint(der_bytes: &[u8]) -> String {
    let hash = Sha256::digest(der_bytes);
    hash.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fingerprint_format() {
        let fake_cert = b"fake certificate data for testing";
        let fp = certificate_fingerprint(fake_cert);
        // 32 bytes = 64 hex chars + 31 colons = 95 chars in total
        assert_eq!(fp.len(), 95);
        assert!(fp.contains(':'));
        // Every segment must be 2 hex chars
        for segment in fp.split(':') {
            assert_eq!(segment.len(), 2);
            assert!(segment.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }
}
