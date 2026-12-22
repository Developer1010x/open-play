//! The approval-code exchange of `openplay-crypto` (`pairing.rs`), for the
//! Android app over JNI. See README.md for the Kotlin declarations.
//!
//! `pairing.rs` is compiled in unmodified with `#[path]`, as the wasm spike does
//! (`docs/browser-sender.md`), so its own unit tests run here too and the two
//! cannot drift. Depending on `openplay-crypto` instead would bring rustls and
//! rcgen, and with them ring and aws-lc-sys, into the Android build.

// pairing.rs's shared-vector tests (`pairing/fixtures.rs`) name the certificate
// fingerprint, which lives in openplay-crypto's TLS code. The host-only
// dev-dependency gives it; an Android test build leaves those tests out.
#[cfg(all(test, not(target_os = "android")))]
use openplay_crypto::certificate_fingerprint;

#[allow(dead_code)] // PairedStore and friends: the app keeps its own store.
#[path = "../../openplay-crypto/src/pairing.rs"]
mod pairing;

pub mod facade;
mod jni_api;
