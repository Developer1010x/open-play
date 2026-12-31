# fixtures/links

Test vectors for Shared Clipboard, Quick Send and Pick Up. Written by `links_fixtures.rs` and `pickup_fixtures.rs` in `crates/abilities/openplay-abilities/tests/`; replayed by `ClipboardFixturesTest`, `FilesFixturesTest` and `PickUpFixturesTest` in `android/core-links`.

| File | What it holds |
|---|---|
| `clipboard.json` | Shared Clipboard on the `clipboard` data channel: the frames written for an item or the refusal, what is made of each frame received, and the echo rule. |
| `files_frames.json` | Quick Send frames on the `files` channel: every control frame written, and decoding of good and bad frames with the error. |
| `file_names.json` | `sanitize_file_name` cases and `QuickSend::offer` with the default limits. |
| `files_transfer.json` | Whole transfers between a sender and a receiver, every frame both ways and the files saved, plus receiver scripts. |
| `files_blocks.json` | Quick Send compression (`0x03`): the offer and accept that agree on it, one small block, and what a receiver does with it whole, damaged or unasked. Not replayed in Kotlin yet (B17). |
| `pickup.json` | Pick Up: `validate_link` for many inputs, each accepted with its normalised form or refused with the error, and scripted runs of `LinkPrompt`. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test links_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test pickup_fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
