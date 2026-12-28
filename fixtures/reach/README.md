# fixtures/reach

Test vectors for Reach. Written by `crates/net/openplay-reach/src/id/fixtures.rs` and by tests in `crates/apps/openplay-receiver/src/net/` (`reach_gate_fixtures` in `tests.rs`, `reach_backoff_fixtures` in `reach/tests.rs`). Replayed by `ReachFixturesTest` and `ReachBackoffFixturesTest` in `android/core-reach` and `ReachGateFixturesTest` in `android/core-protocol`.

| File | What it holds |
|---|---|
| `ids.json` | Reach IDs: fixed sets of values with their text form, and parsing of typed text, accepted or refused with Rust's error. |
| `messages.json` | The relay's control messages as Rust writes them, how inputs are read, the paths and limits, and the sender's `ConnectRequest`. |
| `addresses.json` | `RelayAddress::from_str` of what a user types: the address shown, or the error. |
| `gate.json` | The receiver gate's rules for a sender that came through a relay: scripts with the replies, closed connections and screen state after each step. |
| `backoff.json` | The receiver's waits between two Reach IDs. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-reach fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
