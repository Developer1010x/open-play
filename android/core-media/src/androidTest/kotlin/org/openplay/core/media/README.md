# android/core-media/src/androidTest/kotlin/org/openplay/core/media

Instrumented tests of the media half.

- `InteropTest.kt`: `ReceiverMedia` answers the offer of the Rust sender pipeline example over a plain TCP line protocol; run only when asked, with the host and port as arguments.
- `LoopbackTest.kt`: Two connections in one process on the device: a libwebrtc sender with a synthetic picture or a sound track, and `ReceiverMedia` answering it (the second test checks the live-captions audio tap).

For status and usage see [android/core-media/src/androidTest/README.md](../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
