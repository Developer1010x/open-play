# tools/uxplay-ref/src

The Rust side of `uxplay-ref`: safe wrappers that call UxPlay's C.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the FFI declarations for the FairPlay C, and `playfair()`, which returns `None` where the C is not built so a test can say it skipped. |
| `crypto.rs` | Wrappers for UxPlay's pairing, SRP and mirror-stream C. Built only where OpenSSL's headers are found. |
| `crypto_stub.rs` | Stand-in for `crypto.rs` where OpenSSL's headers were not found: the same API, never reached. |

Status and usage: [the crate README](../README.md).
