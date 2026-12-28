# crates/core

The base crates that the other layers build on.

| Crate | What it holds |
|---|---|
| [`openplay-common`](openplay-common/README.md) | `AppConfig` (the `config.toml` model), config and data paths, logging setup, and constants shared between crates. |
| [`openplay-protocol`](openplay-protocol/README.md) | The wire format of OpenPlay signaling (`SignalingMessage`) and the connection state machines. Data and logic only, no I/O. |
| [`openplay-crypto`](openplay-crypto/README.md) | The self-signed certificate, the TLS settings, the approval code and the remembered devices. |
| [`openplay-crypto-jni`](openplay-crypto-jni/README.md) | The approval-code exchange and the remembered-device check of `openplay-crypto`, for the Android app over JNI. |

Status and usage are in each crate's README. The other layers:
[../README.md](../README.md).
