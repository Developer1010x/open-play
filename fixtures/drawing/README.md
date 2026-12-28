# fixtures/drawing

Test vectors for presenter drawing on the receiver. Written by `crates/apps/openplay-receiver/src/window/annotate/fixtures.rs`; replayed by `DrawingFixturesTest` in `android/core-drawing`.

| File | What it holds |
|---|---|
| `board.json` | The `Board`: its limits, the pens, and scripted runs with the state after each step. |
| `tidy.json` | Strokes in pixels and what `tidy::recognise` makes of them: a line, an arrow, a rectangle, an ellipse, or `null`. |
| `mapping.json` | `layout::picture_rect` and `normalise`/`denormalise` between screen and picture. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
