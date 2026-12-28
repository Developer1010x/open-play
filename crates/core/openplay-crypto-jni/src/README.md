# crates/core/openplay-crypto-jni/src

Source of the `openplay-crypto-jni` crate: the approval-code exchange of `openplay-crypto`, for the Android app over JNI.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Compiles `pairing.rs` of `openplay-crypto` in with `#[path]`, so both crates share one copy of that file. |
| `facade.rs` | The plain Rust face of `pairing.rs` for a foreign caller: numeric handles, bytes in and out, and an `ErrorCode` for every failure. Every rule of the bridge is here. |
| `jni_api.rs` | The native methods of `org.openplay.core.crypto.Pairing`. Each one converts arrays and calls the facade; an error or panic becomes a Java exception. |

Status, the Kotlin declarations and usage are in the crate's README: [../README.md](../README.md).
