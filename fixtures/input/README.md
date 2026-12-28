# fixtures/input

Test vectors for touch control. Written by `crates/abilities/openplay-abilities/tests/input_fixtures.rs`; replayed by `InputFixturesTest` and `InputWireFixturesTest` in `android/core-input`.

| File | What it holds |
|---|---|
| `limits.json` | Every limit the receiving host enforces and the `InputConfig` defaults, with `check_button` at each edge. |
| `sender.json` | Scripted runs of `SenderInput` (`arm`, `begin_capture`, `capture`, `release`), with the result and state after each. |
| `wire.json` | The bytes of the `input` data channel: each event, heartbeat and release-all, and what the computer's reader makes of good and hostile messages. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test input_fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
