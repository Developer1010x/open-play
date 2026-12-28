# android/core-drawing/src/main/kotlin/org/openplay/core/drawing

The drawing board, shape tidying, the picture mapping and the presenter rules.

- `Board.kt`: `Board`: the strokes drawn on each sender's tile, the pens, undo and clear; with `Pen`, `Stroke` and `Ink`.
- `Geometry.kt`: `Point` and `Rect` in single-precision floats, and the rounding helper the mapping uses.
- `Mapping.kt`: Where the video picture goes in a view (letterboxed), and how a touch maps onto the picture and back.
- `Presenter.kt`: Who may draw, and how presenter control moves between senders.
- `Tidy.kt`: `Tidy`: turns a finished hand-drawn stroke into a line, arrow, rectangle or ellipse, or leaves it as drawn; with the `Shape` it found.

For status and usage see [android/core-drawing/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
