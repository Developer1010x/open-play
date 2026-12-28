# crates/core/openplay-crypto/src/pairing

Test code for `../pairing.rs`.

| Name | What it holds |
|---|---|
| `fixtures.rs` | Builds the pairing vectors from what the code does now and compares them with the files in `fixtures/crypto/`, which the Kotlin port must also pass. The SPAKE2 randomness comes from a seeded generator here, through a private constructor. |

The fixture format is described in [fixtures/README.md](../../../../../fixtures/README.md).

Module list: [../README.md](../README.md).
