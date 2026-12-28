# crates/apps/openplay-receiver/src/window/annotate

Submodules of `../annotate.rs`, the drawing over the video.

| Name | What it holds |
|---|---|
| `tidy.rs` | Turns a finished hand-drawn stroke into a straight line, an arrow, a rectangle or an ellipse by geometric fitting; anything else is left as drawn. |
| `fixtures.rs` | Tests that run the shared drawing vectors in `fixtures/drawing/`, which the Kotlin port must also pass. |

For status and usage see [the README of `window/`](../README.md).
