# fixtures/protocol

Test vectors for the OpenPlay signaling wire format. Written by `crates/core/openplay-protocol/tests/fixtures.rs`; replayed by `ProtocolFixturesTest` in `android/core-protocol` (`GateTest` there also reads `check_name.json`).

| File | What it holds |
|---|---|
| `messages.json` | Every `SignalingMessage` variant and every reason or action value, as the exact text Rust sends. |
| `inputs.json` | Raw WebSocket text, each marked refused (by parsing or by validation) or accepted, with the receiver's own reply where it has one. |
| `check_name.json` | `check_name` for display names: the input, whether it is accepted, and the error. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-protocol fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
