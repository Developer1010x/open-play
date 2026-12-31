# android/core-captions

Live captions on the Android receiver: the caption rules of `crates/media/openplay-captions` (text cleaning, the overlap rule, the bounded audio queue, the silence gate) and the parts the app's speech recogniser adapter needs (audio conversion, the availability rule, the controller, the switch, the restart rule and the pipe's writer). The adapter itself needs the Android SDK and is in the app (`app/.../receive/captions`).

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol`.
- Shared fixtures its tests replay: `fixtures/captions`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/captions](src/main/kotlin/org/openplay/core/captions/README.md) and [src/test/kotlin/org/openplay/core/captions](src/test/kotlin/org/openplay/core/captions/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#live-captions).
