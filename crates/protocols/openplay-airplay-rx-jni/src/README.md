# crates/protocols/openplay-airplay-rx-jni/src

The source of `openplay-airplay-rx-jni`: the Rust AirPlay receiver behind a handle, for the Android app.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header and the module list. |
| `facade.rs` | The plain Rust face of the receiver for a foreign caller: a numeric handle, events as text lines, frames copied into the caller's buffer. |
| `jni_api.rs` | The native methods of `org.openplay.core.airplay.AirPlayNative`. Each one only converts arguments and calls `facade`. |

Status and usage: [the crate README](../README.md).
