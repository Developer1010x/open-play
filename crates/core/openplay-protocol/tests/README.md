# crates/core/openplay-protocol/tests

Integration tests of `openplay-protocol`.

| Name | What it holds |
|---|---|
| `protocol_test.rs` | JSON round trips, allowed and refused state transitions, message-to-event mapping, the limits of `validate`, and the ability messages. |
| `fixtures.rs` | Builds the wire vectors from what the code does now and compares them with the files in `fixtures/protocol/`, which the Kotlin port must also pass. |

The fixture format is described in [fixtures/README.md](../../../../fixtures/README.md).

Status and usage are in the crate's README: [../README.md](../README.md).
