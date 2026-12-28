# android/core-camera/src/test/kotlin/org/openplay/core/camera

Tests of Camera Link.

- `CameraFixturesTest.kt`: Replays `fixtures/camera/params.json`, `frames.json` and `session.json`.
- `CameraShareTest.kt`: The phone's end on its own, and fed into the computer's rules in one JVM.
- `CameraWireFixturesTest.kt`: Replays `fixtures/camera/wire.json`, then runs a phone and a computer over an in-memory channel.

For status and usage see [android/core-camera/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
