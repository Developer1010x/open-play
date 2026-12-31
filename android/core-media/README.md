# android/core-media

Receiving a cast's media on Android: a WebRTC answerer over libwebrtc, held to H.264 and Opus, with trickle ICE both ways, a video sink, an optional tap of the decoded sound (live captions), statistics, and the sender's data channels as `core-links`' `DataChannel`.

- Kind: Android library (the `android.library` Gradle plugin; needs the Android SDK). It is the one module with the WebRTC dependency.
- Depends on: `core-protocol`, `core-links` and the `webrtc-android` library.
- Shared fixtures its tests replay: none. Its tests are instrumented tests that run on a device or emulator.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources: [src/main](src/main/README.md) and [src/androidTest](src/androidTest/README.md). The package folders are [src/main/kotlin/org/openplay/core/media](src/main/kotlin/org/openplay/core/media/README.md) and [src/androidTest/kotlin/org/openplay/core/media](src/androidTest/kotlin/org/openplay/core/media/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#what-is-here).
