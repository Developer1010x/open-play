# fixtures/captions

Test vectors for live captions. Written by `crates/media/openplay-captions/tests/fixtures.rs`; replayed by `CaptionFixturesTest` in `android/core-captions`.

| File | What it holds |
|---|---|
| `text.json` | `sanitise_caption`: raw model text and limits in, the lines shown (or `null`) out. |
| `commit.json` | Scripted runs of `Committer::commit` and `reset`, with what each call treats as new. |
| `queue.json` | `AudioQueue` scripts with every counter after each step, and `is_silent` cases. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-captions --test fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
