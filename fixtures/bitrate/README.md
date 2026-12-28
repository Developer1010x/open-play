# fixtures/bitrate

A test vector for the bitrate controller. Written by the test in `crates/media/openplay-pipeline/src/bitrate.rs`; replayed by `BitrateControllerTest` in `android/core-protocol`.

| File | What it holds |
|---|---|
| `trace.csv` | Network samples of several made-up links (packets received and lost, jitter, bytes) and what `BitrateController` answers to each: `-`, or the new target and its reason. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-pipeline --lib bitrate
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
