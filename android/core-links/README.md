# android/core-links

Shared Clipboard and Quick Send on their WebRTC data channels (every frame, both ends of each, file name cleaning, the folder files are saved to), and Pick Up's link check and pending-link prompt. WebRTC itself is not here: the app plugs its data channel in through the `DataChannel` interface.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol`.
- Shared fixtures its tests replay: `fixtures/links`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/links](src/main/kotlin/org/openplay/core/links/README.md) and [src/test/kotlin/org/openplay/core/links](src/test/kotlin/org/openplay/core/links/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#shared-clipboard-and-quick-send-core-links).
