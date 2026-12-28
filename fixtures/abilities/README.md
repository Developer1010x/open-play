# fixtures/abilities

Test vectors for abilities and their grants. Written by `crates/abilities/openplay-abilities/tests/fixtures.rs`; replayed by `AbilityFixturesTest` in `android/core-abilities`.

| File | What it holds |
|---|---|
| `abilities.json` | Every ability with its wire name, whether it allows "always", and its prompt text; the scope names and the default; names that are not an ability. |
| `grants.json` | The grant and prompt decision table: scripted steps with the result, the open prompt and every grant after each step. |

The Rust test writes these files; never edit them by hand. Regenerate with:

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures
```

Without the variable the same test compares the files with what Rust does now.

See [../README.md](../README.md) for every field, how to read the vectors, and the rules for changing them.
