# android/core-input

Touch control of the computer from the phone, the sending half: a port of `SenderInput` and the host's limits from `crates/abilities/openplay-abilities/src/input`, plus the phone's trackpad gestures, its release-everything rules and the messages of the `input` data channel.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-abilities` and `core-links`.
- Shared fixtures its tests replay: `fixtures/input`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/input](src/main/kotlin/org/openplay/core/input/README.md) and [src/test/kotlin/org/openplay/core/input](src/test/kotlin/org/openplay/core/input/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#touch-control-core-input).
