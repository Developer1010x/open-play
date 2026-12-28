# android/core-links/src/test/kotlin/org/openplay/core/links

Tests of Shared Clipboard, Quick Send and Pick Up.

- `ClipboardFixturesTest.kt`: Replays `fixtures/links/clipboard.json`.
- `ClipboardTest.kt`: The unit tests of the Rust clipboard code, ported, and the channel's limits.
- `DirectorySinkTest.kt`: The unit tests of the Rust destination folder code, ported.
- `FilesFixturesTest.kt`: Replays `fixtures/links/files_frames.json`, `file_names.json` and `files_transfer.json`.
- `FilesUnitTest.kt`: The unit tests of the Rust frame, name and transfer code, ported.
- `LoopbackTest.kt`: A Kotlin sender and a Kotlin receiver through the `DataChannel` interface, over an in-memory channel.
- `NoContentInLogsTest.kt`: Checks that this module has no logger, so clipboard text, file names and file bytes cannot reach a log.
- `PickUpFixturesTest.kt`: Replays `fixtures/links/pickup.json`, and names every case where the Kotlin check refuses what Rust accepts.
- `PickUpTest.kt`: Pick Up behaviour the shared vectors do not reach.
- `TestSupport.kt`: Test helpers: the fixture reader, JSON shortcuts, fake grants and clock, and an in-memory channel pair.
- `TransferTest.kt`: Both ends of a transfer against each other with no network.

For status and usage see [android/core-links/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
