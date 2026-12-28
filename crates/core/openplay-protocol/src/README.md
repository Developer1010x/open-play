# crates/core/openplay-protocol/src

Source of the `openplay-protocol` crate: the wire format of OpenPlay signaling and the connection state machines. Data and logic only, no I/O.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Re-exports everything in the two modules. |
| `message.rs` | `SignalingMessage` and the types inside it, the size limits that `validate` checks, the name check for what is shown on a prompt, and the ability messages. |
| `state.rs` | The sender and receiver state machines, their events, and the mapping from a received message to an event. |

Status and usage are in the crate's README: [../README.md](../README.md).
