# android/core-camera

Camera Link, the phone as the computer's webcam: the stream parameters, the frame queue and watchdog, the messages on the `camera` data channel, the computer's session rules and the phone's end. A port of `crates/abilities/openplay-abilities/src/camera_link`. The camera itself is the app's, behind the `CameraCapture` interface.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: `core-abilities` and `core-links`.
- Shared fixtures its tests replay: `fixtures/camera`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/camera](src/main/kotlin/org/openplay/core/camera/README.md) and [src/test/kotlin/org/openplay/core/camera](src/test/kotlin/org/openplay/core/camera/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#camera-link-core-camera).
