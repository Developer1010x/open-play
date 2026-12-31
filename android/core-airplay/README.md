# android/core-airplay

The Kotlin face of OpenPlay's Rust AirPlay receiver (`crates/protocols/openplay-airplay-rx-jni`): the native method declarations and the events the Rust side reports. No AirPlay, pairing or FairPlay code is written in Kotlin.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: no other module.
- Shared fixtures its tests replay: none. One test calls the Rust library when `-Popenplay.airplayJniLib=<path>` is given.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/airplay](src/main/kotlin/org/openplay/core/airplay/README.md) and [src/test/kotlin/org/openplay/core/airplay](src/test/kotlin/org/openplay/core/airplay/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#what-is-here).
