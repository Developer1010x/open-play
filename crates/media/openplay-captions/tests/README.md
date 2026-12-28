# crates/media/openplay-captions/tests

Integration tests of `openplay-captions`.

| Name | What it holds |
|---|---|
| `fixtures.rs` | Checks the shared caption vectors in `fixtures/captions/`, which the Kotlin port must also pass. |
| `hygiene.rs` | Source and dependency hygiene: scans the crate for things the design note forbids, such as log and print macros. |
| `pinned_table.rs` | Checks that the pinned model table equals the design note and is well formed. |
| `whisper_stderr.rs` | Checks that whisper.cpp prints nothing to stderr when an engine is made and used. Needs a real model file, so its tests are `#[ignore]`d. |

Status and usage: [the crate README](../README.md).
