# android/core-sender

The phone as a sender, the signaling side: the receiver target (discovered and pinned, or typed and unpinned, as two types), TLS with the pin, a WebSocket client, the handshake that waits for Allow and the receiver's proof, and the `ability` exchange during a share. A port of the Rust sender's `casting/openplay` code. A receiver reached by Reach ID runs over `core-reach`'s pipe, unpinned, with nothing remembered. The pairing itself is the Rust `pairing.rs` through `core-crypto`'s JNI; the media is in the app.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol`, `core-crypto`, `core-links` and `core-reach` (which brings `core-net`, for the pipe).
- Shared fixtures its tests replay: `fixtures/crypto` (`certificate_fingerprint.json`). One test runs the Rust receiver when `-Popenplay.jniLib` and `-Popenplay.rustReceiver` are given.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/sender](src/main/kotlin/org/openplay/core/sender/README.md) and [src/test/kotlin/org/openplay/core/sender](src/test/kotlin/org/openplay/core/sender/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#share-screen-core-sender-and-the-phone-app).
