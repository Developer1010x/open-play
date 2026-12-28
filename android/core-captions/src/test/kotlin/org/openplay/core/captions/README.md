# android/core-captions/src/test/kotlin/org/openplay/core/captions

Tests of the caption rules and the controller.

- `AvailabilityTest.kt`: When captions may be offered, what the recogniser is asked for, and the wording of the notices.
- `CaptionFixturesTest.kt`: Replays `fixtures/captions/text.json`, `commit.json` and `queue.json`.
- `DownmixTest.kt`: The audio conversion: rates, channels, how the input is cut, malformed calls.
- `HygieneTest.kt`: Checks that nothing said can reach a log, a file, the clipboard or the network from this module.
- `LiveCaptionsTest.kt`: The controller: turning on and off, what reaches the recogniser, what is shown and what is forgotten.

For status and usage see [android/core-captions/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
