# android/core-drawing/src/test/kotlin/org/openplay/core/drawing

Tests of the drawing rules.

- `BoardTest.kt`: The tests of `annotate.rs`, ported, plus the Android-only parts.
- `DrawingFixturesTest.kt`: Replays `fixtures/drawing/board.json`, `tidy.json` and `mapping.json`.
- `MappingAndPresenterTest.kt`: The picture-rectangle tests of `layout.rs` and the presenter tests of `actions.rs`, ported.
- `Samples.kt`: Synthetic hand-drawn strokes for the tests (a noisy circle, a jittered path) and small helpers.
- `TidyTest.kt`: The tests of `tidy.rs`, ported.

For status and usage see [android/core-drawing/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
