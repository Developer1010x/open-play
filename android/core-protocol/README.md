# android/core-protocol

The wire format and the receiver's gate: every `SignalingMessage` with a JSON codec that writes what the Rust side writes, the validation limits, the name check, the receiver `Gate` (Allow, then the code or a remembered proof), the pairing interfaces the gate calls, the SDP codec rule and the bit rate controller.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes). Uses `kotlinx-serialization-json`.
- Depends on: no other module.
- Shared fixtures its tests replay: `fixtures/protocol`, `fixtures/reach` (`gate.json`) and `fixtures/bitrate`. `fixtures/crypto` is named by a test that is disabled, because those vectors need the JNI library.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/protocol](src/main/kotlin/org/openplay/core/protocol/README.md) and [src/test/kotlin/org/openplay/core/protocol](src/test/kotlin/org/openplay/core/protocol/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#gate-rules).
