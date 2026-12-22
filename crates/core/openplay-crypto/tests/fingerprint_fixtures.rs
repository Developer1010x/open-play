//! The certificate fingerprint vectors in `fixtures/crypto/certificate_fingerprint.json`,
//! which the Kotlin port (`android/core-net`) must also pass (`fixtures/README.md`).
//!
//! Not in `src/pairing/fixtures.rs`: that file is compiled into
//! `openplay-crypto-jni` too, which has no certificates.
//!
//! A certificate cannot be made again from a seed (rcgen draws the key and the
//! ECDSA nonce itself), so the regenerate run saves a freshly generated one and
//! the compare run recomputes the fingerprint of the saved certificate.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-crypto fixtures` writes the file.

use openplay_crypto::{certificate_fingerprint, CertificateManager};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use serde_json::{json, Value};
use std::path::PathBuf;

const NAME: &str = "crypto/certificate_fingerprint.json";

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(NAME)
}

fn regenerating() -> bool {
    std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some()
}

/// Lower-case hex with every other character dropped: `normalise` in `pairing.rs`
/// and `normalise_fingerprint` in `tls.rs`, both private. `remembered.json`
/// pins the same rule through the real `normalise`.
fn normalise(fp: &str) -> String {
    fp.chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The saved certificate, or a new one when regenerating or when there is none.
fn certificate_pem() -> String {
    let saved = (!regenerating())
        .then(|| std::fs::read_to_string(path()).ok())
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|saved| {
            saved["cases"]
                .as_array()?
                .iter()
                .find_map(|c| c["cert_pem"].as_str().map(str::to_string))
        });
    saved.unwrap_or_else(|| {
        let manager = CertificateManager::generate().unwrap();
        let der = CertificateDer::from_pem_slice(manager.cert_pem().as_bytes()).unwrap();
        assert_eq!(manager.fingerprint(), certificate_fingerprint(&der));
        manager.cert_pem().to_string()
    })
}

#[test]
fn certificate_fingerprint_fixtures() {
    let cert_pem = certificate_pem();
    let der = CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap();

    let mut cases: Vec<Value> = [
        ("empty", b"".to_vec()),
        ("fixture_text", b"openplay fixture certificate".to_vec()),
        ("all_byte_values", (0..=255u8).collect()),
    ]
    .into_iter()
    .map(|(name, bytes)| {
        let fp = certificate_fingerprint(&bytes);
        json!({ "name": name, "der_hex": to_hex(&bytes), "fingerprint": fp, "normalised": normalise(&fp) })
    })
    .collect();
    let fp = certificate_fingerprint(&der);
    cases.push(json!({
        "name": "generated_certificate",
        "cert_pem": cert_pem,
        "fingerprint": fp,
        "normalised": normalise(&fp),
    }));
    let fresh = json!({
        "about": "certificate_fingerprint (crates/core/openplay-crypto/src/lib.rs): SHA-256 of \
                  the DER bytes, upper-case hex pairs joined by ':'. This is the fp TXT value \
                  and the fingerprint the code is bound to. `normalised` is lower-case hex \
                  with every non-hex character dropped (pairing.rs, tls.rs). \
                  generated_certificate is a CertificateManager certificate (public part \
                  only); read its PEM and hash the DER.",
        "cases": cases,
    });

    let regenerate = "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-crypto fixtures";
    if regenerating() {
        std::fs::create_dir_all(path().parent().unwrap()).unwrap();
        std::fs::write(path(), serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: Value = std::fs::read_to_string(path())
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/{NAME} ({e}). Write it with: {regenerate}")
        });
    assert!(
        saved == fresh,
        "fixtures/{NAME} no longer matches what the Rust code does.\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md).\n\
         saved: {saved}\nnow:   {fresh}"
    );
}
