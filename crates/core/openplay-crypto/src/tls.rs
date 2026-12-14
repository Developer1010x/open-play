//! rustls setup for the OpenPlay signaling channel.
//!
//! The receiver's certificate is self-signed and its address is a bare LAN IP,
//! so the normal webpki way does not work for either end: there is no CA to
//! chain to and no hostname to match. Instead, the sender pins the SHA-256
//! fingerprint of the receiver's certificate. mDNS already advertises it in the
//! `fp` TXT key.
//!
//! # What pinning does and does not buy
//!
//! The TXT record is not authenticated. An attacker on the same LAN can
//! advertise a receiver with their own fingerprint, and a sender which has
//! never seen the real one will pin the attacker's certificate. So pinning
//! protects against a passive eavesdropper, and catches a changed certificate
//! on any *later* connection. But pinning alone does not authenticate the
//! receiver. That is done by the approval code in [`crate::pairing`], which is
//! bound to the fingerprint of the certificate actually shown on the
//! connection.

use anyhow::{anyhow, Context, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, ServerConfig, SignatureScheme,
};
use std::sync::{Arc, Mutex};

use crate::{certificate_fingerprint, CertificateManager};

impl CertificateManager {
    /// Makes a rustls [`ServerConfig`] with this manager's certificate.
    ///
    /// We do not ask for client certificates. The sender is authenticated by the
    /// pairing exchange, not by TLS.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>> {
        let certs = CertificateDer::pem_slice_iter(self.cert_pem().as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .context("Failed to parse certificate PEM")?;
        if certs.is_empty() {
            return Err(anyhow!("Certificate PEM contained no certificates"));
        }

        // A PEM with no key in it is an error here too (`NoItemsFound`).
        let key = PrivateKeyDer::from_pem_slice(self.key_pem().as_bytes())
            .context("Failed to parse private key PEM")?;

        // The provider is chosen the same way as for the client configs below: the
        // process default if one is installed, otherwise aws-lc-rs. rustls 0.23.49
        // deprecated `ServerConfig::builder()` because it picks one implicitly.
        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("Failed to set the TLS protocol versions")?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .context("Failed to build rustls ServerConfig")?;

        Ok(Arc::new(config))
    }
}

/// Makes a rustls [`ClientConfig`] which accepts only one certificate: the one
/// whose SHA-256 fingerprint matches `expected_fingerprint`.
///
/// `expected_fingerprint` comes from the `fp` TXT key of the receiver's mDNS
/// record. Case and separators are ignored in comparison, so `A3:B2:...`,
/// `a3b2...` and `a3-b2-...` are the same.
///
/// See the module documentation for what this does not protect against.
pub fn client_config_pinned(expected_fingerprint: &str) -> Result<Arc<ClientConfig>> {
    let normalised = normalise_fingerprint(expected_fingerprint);
    if normalised.len() != 64 {
        return Err(anyhow!(
            "Expected a 64-hex-digit SHA-256 fingerprint, got {} digits",
            normalised.len()
        ));
    }

    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

    let verifier = PinnedCertVerifier {
        expected: normalised,
        algorithms: provider.signature_verification_algorithms,
    };

    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("Failed to select TLS protocol versions")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();

    Ok(Arc::new(config))
}

/// [`client_config_unpinned`] puts the certificate it saw here.
pub type SeenFingerprint = Arc<Mutex<Option<String>>>;

/// Makes a rustls [`ClientConfig`] which accepts any certificate and notes down
/// its fingerprint. Used for a receiver added by address.
///
/// On its own this authenticates nothing. The caller must run the code exchange
/// of [`crate::pairing`] against the noted fingerprint, and must not send
/// anything it would not show a stranger until the receiver has proved it.
pub fn client_config_unpinned() -> Result<(Arc<ClientConfig>, SeenFingerprint)> {
    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

    let seen = SeenFingerprint::default();
    let verifier = RecordingCertVerifier {
        seen: Arc::clone(&seen),
        algorithms: provider.signature_verification_algorithms,
    };

    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("Failed to select TLS protocol versions")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();

    Ok((Arc::new(config), seen))
}

#[derive(Debug)]
struct RecordingCertVerifier {
    seen: SeenFingerprint,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for RecordingCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        *seen = Some(certificate_fingerprint(end_entity.as_ref()));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Converts to lowercase and removes separators, so fingerprints compare by value.
fn normalise_fingerprint(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// A [`ServerCertVerifier`] which accepts only one certificate, by fingerprint.
///
/// Signature verification is still done by the crypto provider. Pinning
/// replaces only the *identity* check. A pinned certificate which cannot sign
/// the handshake is still rejected.
#[derive(Debug)]
struct PinnedCertVerifier {
    expected: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let presented = normalise_fingerprint(&certificate_fingerprint(end_entity.as_ref()));

        if presented == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::General(format!(
                "certificate fingerprint mismatch: receiver presented {presented}, \
                 mDNS advertised {}",
                self.expected
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calls the verifier directly, since this is where pinning actually decides.
    fn verify_against(pinned: &str, cert_der: &[u8]) -> Result<ServerCertVerified, TlsError> {
        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
        let verifier = PinnedCertVerifier {
            expected: normalise_fingerprint(pinned),
            algorithms: provider.signature_verification_algorithms,
        };
        verifier.verify_server_cert(
            &CertificateDer::from(cert_der.to_vec()),
            &[],
            &ServerName::try_from("192.168.1.10").unwrap(),
            &[],
            UnixTime::now(),
        )
    }

    #[test]
    fn server_config_builds_from_a_generated_certificate() {
        let mgr = CertificateManager::generate().unwrap();
        assert!(mgr.server_config().is_ok());
    }

    /// The key is read from a file, so it can be damaged or the wrong file. That
    /// must fail when the receiver starts, with a message which names the key.
    #[test]
    fn server_config_refuses_a_key_file_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let key_path = CertificateManager::key_path(dir.path());
        CertificateManager::load_or_generate(dir.path()).unwrap();
        let saved = CertificateManager::load_or_generate(dir.path()).unwrap();
        assert!(saved.server_config().is_ok());

        // Valid PEM, but a certificate.
        std::fs::write(&key_path, saved.cert_pem()).unwrap();
        let damaged = CertificateManager::load_or_generate(dir.path()).unwrap();
        let err = damaged.server_config().unwrap_err();
        assert!(
            err.to_string().contains("private key"),
            "expected an error about the key, got {err}"
        );
    }

    #[test]
    fn verifier_accepts_the_pinned_certificate() {
        let mgr = CertificateManager::generate().unwrap();
        assert!(verify_against(mgr.fingerprint(), mgr.cert_der()).is_ok());
    }

    #[test]
    fn verifier_rejects_a_different_certificate() {
        let receiver = CertificateManager::generate().unwrap();
        let impostor = CertificateManager::generate().unwrap();
        assert_ne!(receiver.fingerprint(), impostor.fingerprint());

        // Sender pinned the real receiver, but an impostor replies.
        let err = verify_against(receiver.fingerprint(), impostor.cert_der()).unwrap_err();
        assert!(
            err.to_string().contains("fingerprint mismatch"),
            "expected a mismatch error, got {err}"
        );
    }

    #[test]
    fn fingerprint_comparison_ignores_case_and_separators() {
        let mgr = CertificateManager::generate().unwrap();
        let colonned = mgr.fingerprint().to_string();
        let bare = colonned.replace(':', "");

        assert!(verify_against(&colonned, mgr.cert_der()).is_ok());
        assert!(verify_against(&bare, mgr.cert_der()).is_ok());
        assert!(verify_against(&bare.to_lowercase(), mgr.cert_der()).is_ok());
    }

    #[test]
    fn client_config_rejects_a_malformed_fingerprint() {
        assert!(client_config_pinned("not-a-fingerprint").is_err());
        assert!(client_config_pinned("").is_err());
        // 63 digits, one less than SHA-256.
        assert!(client_config_pinned(&"a".repeat(63)).is_err());
    }

    #[test]
    fn client_config_accepts_the_advertised_form() {
        let mgr = CertificateManager::generate().unwrap();
        assert!(client_config_pinned(mgr.fingerprint()).is_ok());
    }
}
