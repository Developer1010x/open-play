# crates/core/openplay-crypto/src

Source of the `openplay-crypto` crate: the receiver's certificate, the TLS settings for signaling, the approval code and the remembered devices.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Re-exports the types and holds `certificate_fingerprint`, the SHA-256 fingerprint of a certificate. |
| `certs.rs` | `CertificateManager`: generates, saves, loads and fingerprints the self-signed certificate and key, and sets who may read the key file and the data directory. |
| `tls.rs` | rustls configurations for the signaling channel: the server's, a client pinned to a certificate fingerprint, and an unpinned client. |
| `pairing.rs` | Approval by code: the SPAKE2 exchange with the code as password, bound to the receiver's certificate fingerprint. Also the proof for a remembered device and `PairedStore`, the file of remembered secrets. |
| `pairing/` | Shared pairing vectors, compared with the files in `fixtures/crypto/`. |

`pairing.rs` is also compiled into [`openplay-crypto-jni`](../../openplay-crypto-jni/README.md). The security decisions are recorded in [docs/crypto.md](../../../../docs/crypto.md).

Status and usage are in the crate's README: [../README.md](../README.md).
