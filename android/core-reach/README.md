# android/core-reach

The client side of Reach: the Reach ID, the relay address, the relay's control messages, and parking at or connecting through a relay over the JDK's TLS and this module's own WebSocket client. Also the receiver's place at a relay, the app's receiving switch (`ReachReceiver`), the typed STUN server and the words on screen. A port of `crates/net/openplay-reach`.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-net`; `core-crypto` and `core-sender` in tests only. `core-sender` and the app depend on it.
- Shared fixtures its tests replay: `fixtures/reach`. One test runs the Rust relay and Reach client when `-Popenplay.rustRelay`, `-Popenplay.rustReachProbe` and `-Popenplay.jniLib` are given.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/reach](src/main/kotlin/org/openplay/core/reach/README.md) and [src/test/kotlin/org/openplay/core/reach](src/test/kotlin/org/openplay/core/reach/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#reach-core-reach).
