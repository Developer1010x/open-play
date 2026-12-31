# android/core-abilities

The ability rules shared by Quick Send, Shared Clipboard, Pick Up, Notice Sync, touch control and Camera Link: the set of abilities and their wire names, per-device grants, and the one ability consent prompt. A port of the Rust crate `crates/abilities/openplay-abilities`.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol`.
- Shared fixtures its tests replay: `fixtures/abilities`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/abilities](src/main/kotlin/org/openplay/core/abilities/README.md) and [src/test/kotlin/org/openplay/core/abilities](src/test/kotlin/org/openplay/core/abilities/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#ability-rules-core-abilities).
