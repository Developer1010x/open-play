# openplay-crypto

Self-signed ECDSA P-256 certificate lifecycle for the OpenPlay WebRTC connection:
generate, persist, load and fingerprint.

> **Status: in use.** The receiver calls `CertificateManager::load_or_generate`
> and serves `server_config()`; the sender uses `client_config_pinned`. Pinning
> is **not** authentication — see
> [docs/crypto.md](../../docs/crypto.md#tls-certificates-and-the-signalling-channel).

## What it contains

**`CertificateManager`** — the main type. Wraps a certificate and private key in PEM, DER, and fingerprint form.

- `generate()` — creates a fresh self-signed cert valid 2024–2034 with CN `OpenPlay Device`.
- `load_or_generate(data_dir)` — loads `openplay.crt.pem` + `openplay.key.pem` from `data_dir` if they exist, otherwise generates and saves them. The private key is written with mode `0o600` on Unix.
- Accessors: `cert_pem()`, `key_pem()`, `cert_der()`, `fingerprint()`.
- Static helpers: `cert_path(data_dir)`, `key_path(data_dir)`.

**`certificate_fingerprint(der_bytes)`** — computes a SHA-256 fingerprint of DER-encoded cert bytes and returns it as a colon-separated uppercase hex string (e.g. `AA:BB:CC:...`). The receiver publishes it in its mDNS `fp` TXT key and the sender pins it. Only the receiver is checked, and the record itself is unauthenticated.

**`server_config()`** — builds the rustls server configuration from the certificate.

**`client_config_pinned(fingerprint)`** (`tls.rs`) — builds a rustls client configuration that accepts only the certificate with that SHA-256 fingerprint.

## Why a dedicated crate

It keeps certificate handling and the rustls configuration in one place:
`openplay-signaling` takes a ready-made `ClientConfig` or `ServerConfig`, and the
binaries get them from here. The WebRTC media encryption (DTLS) is handled inside
`webrtcbin` and does not use this certificate.

## Tests

```bash
cargo test -p openplay-crypto
```
