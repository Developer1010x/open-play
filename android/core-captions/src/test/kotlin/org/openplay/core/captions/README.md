# android/core-captions/src/test/kotlin/org/openplay/core/captions

Tests of the caption rules and the controller.

- `AudioPumpTest.kt`: The pipe's writer: pieces that do not block, a pipe nobody reads, a broken one.
- `AvailabilityTest.kt`: When captions may be offered, what the recogniser is asked for, and the wording of the notices.
- `CastCaptionsTest.kt`: The switch: off for each new cast, everything let go when off, a recogniser that dies.
- `CaptionFixturesTest.kt`: Replays `fixtures/captions/text.json`, `commit.json` and `queue.json`.
- `DownmixTest.kt`: The audio conversion: rates, channels, how the input is cut, malformed calls.
- `HygieneTest.kt`: Checks that nothing said can reach a log, a file, the clipboard or the network from this module.
- `LiveCaptionsTest.kt`: The controller: turning on and off, what reaches the recogniser, what is shown and what is forgotten.
- `RecognizerRestartsTest.kt`: Starting again after a sentence or a fault, and giving up.
- `SecondTickTest.kt`: The timer comes round once a second however often the screen is redrawn.

For status and usage see [android/core-captions/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
