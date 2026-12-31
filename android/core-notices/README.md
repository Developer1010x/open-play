# android/core-notices

The phone side of Notice Sync: cleaning a notification, the allow list of apps (empty by default), the checks that decide what is sent, and the messages on the `notices` data channel. A port of `crates/abilities/openplay-abilities/src/notice_sync`.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-protocol` and `core-links`.
- Shared fixtures its tests replay: `fixtures/notices`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/notices](src/main/kotlin/org/openplay/core/notices/README.md) and [src/test/kotlin/org/openplay/core/notices](src/test/kotlin/org/openplay/core/notices/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#notice-sync-core-notices).
