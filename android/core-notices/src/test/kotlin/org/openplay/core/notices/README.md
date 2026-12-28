# android/core-notices/src/test/kotlin/org/openplay/core/notices

Tests of Notice Sync.

- `NoticeFixturesTest.kt`: Replays `fixtures/notices/sanitize.json` and `sync.json`.
- `NoticeSourceTest.kt`: The Rust tests that apply to the phone, ported, plus the rules only the phone has.
- `NoticeWireFixturesTest.kt`: Replays `fixtures/notices/wire.json`, then the phone's channel and its rule for private notices.

For status and usage see [android/core-notices/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
