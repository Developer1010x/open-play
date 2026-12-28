# android/core-input/src/test/kotlin/org/openplay/core/input

Tests of touch control.

- `InputFixturesTest.kt`: Replays `fixtures/input/limits.json` and `sender.json`.
- `InputWireFixturesTest.kt`: Replays `fixtures/input/wire.json`.
- `SenderInputTest.kt`: Ports of the sender tests in the Rust crate's `shared_input.rs`.
- `TouchControlTest.kt`: The trackpad gestures, the release-everything rules and the keyboard field.

For status and usage see [android/core-input/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
