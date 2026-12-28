# fixtures/camera

Test vectors for Camera Link. Written by `crates/abilities/openplay-abilities/tests/camera_fixtures.rs`; replayed by `CameraFixturesTest` and `CameraWireFixturesTest` in `android/core-camera`.

| File | What it holds |
|---|---|
| `params.json` | `StreamParams::new` at and around every limit: accepted, or the refused rule with Rust's message. |
| `frames.json` | `FrameQueue` scripts and `Watchdog` scripts, with the counters after each step. |
| `session.json` | Scripted runs of `CameraLink` with a fake camera, with the state, grants, prompt and counters after each step. |
| `wire.json` | The bytes of the `camera` data channel: start, stop codes and frame messages, and what each side makes of the other's messages. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test camera_fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
