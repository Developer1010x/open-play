# android/core-drawing

Presenter drawing over the video: strokes per sender, the pens, undo and clear, shape tidying, and where the picture goes on screen. Ported from the receiver window (`crates/apps/openplay-receiver/src/window/annotate.rs`, `annotate/tidy.rs`, `layout.rs`). Drawing stays on the screen, so there is no wire format here.

- Kind: pure Kotlin/JVM (the `kotlin.jvm` Gradle plugin; no Android classes).
- Depends on: no other module.
- Shared fixtures its tests replay: `fixtures/drawing`.

- `build.gradle.kts`: The Gradle build of this module: its plugin, its dependencies and what its test task is given.
- `src/`: Sources. The package folders, each with its own README, are [src/main/kotlin/org/openplay/core/drawing](src/main/kotlin/org/openplay/core/drawing/README.md) and [src/test/kotlin/org/openplay/core/drawing](src/test/kotlin/org/openplay/core/drawing/README.md).

For status, build and usage see [android/README.md](../README.md). The rules and what the tests prove are in [docs/android-development.md](../../docs/android-development.md#drawing-core-drawing).
