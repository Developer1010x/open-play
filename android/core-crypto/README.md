# android/core-crypto

The receiver's pairing crypto for the Android app: the native method declarations of the Rust JNI crate `crates/core/openplay-crypto-jni` (the pairing code itself is Rust's `pairing.rs`, not rewritten in Kotlin), the gate's `PairingEngine` over them, and the remembered senders in the Rust file format.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes). Uses `kotlinx-serialization-json`.
- Depends on: `core-protocol`; `core-net` in tests only.
- Shared fixtures its tests replay: none. The tests that call Rust are skipped unless `-Popenplay.jniLib=<path>` (and, for one, `-Popenplay.rustSender=<path>`) is given.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/crypto](src/main/kotlin/org/openplay/core/crypto/README.md) and [src/test/kotlin/org/openplay/core/crypto](src/test/kotlin/org/openplay/core/crypto/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#what-is-here).
