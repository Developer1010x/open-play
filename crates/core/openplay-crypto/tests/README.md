# crates/core/openplay-crypto/tests

Integration tests of `openplay-crypto`.

| Name | What it holds |
|---|---|
| `crypto_test.rs` | `CertificateManager` and `certificate_fingerprint`: PEM and DER output, the fingerprint's format and stability across a reload, and the mode of the key file. |
| `fingerprint_fixtures.rs` | The certificate fingerprint vectors in `fixtures/crypto/certificate_fingerprint.json`, which the Kotlin port must also pass. |
| `paired_store_corruption.rs` | A damaged remembered-devices file is an error and is not replaced by an empty store. |
| `tls_handshake_test.rs` | A real TLS handshake over a loopback socket between `server_config()` and `client_config_pinned()`. |

Status and usage are in the crate's README: [../README.md](../README.md).
