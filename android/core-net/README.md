# android/core-net

The receiver's network side: its certificate and fingerprint, the TLS WebSocket signaling server with the limits of `crates/net/openplay-signaling/src/server.rs`, the session loop that joins the server to the gate, the mDNS record, and the advertiser interface. TLS is the JDK's; the WebSocket framing is this module's own.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol`.
- Shared fixtures its tests replay: `fixtures/crypto` and `fixtures/discovery`. One test also reads the limits out of the Rust sources, and one runs a Rust client when `-Popenplay.rustProbe=<path>` is given.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/net](src/main/kotlin/org/openplay/core/net/README.md) and [src/test/kotlin/org/openplay/core/net](src/test/kotlin/org/openplay/core/net/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#signaling-server-limits-core-net).
