# crates/net/openplay-reach/src

Source of the `openplay-reach` crate: the client side of Reach.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Describes how the two sides meet at a relay and re-exports the types. |
| `client.rs` | `ReachClient`: park at the relay as a receiver, or connect as a sender. |
| `id.rs` | `ReachId`: the ID a receiver shows, made of random characters and a check character. |
| `id/` | Shared Reach vectors, compared with the files in `fixtures/reach/`. |
| `message.rs` | The JSON messages relay and clients exchange before a pipe exists. |
| `stream.rs` | `RelayStream`: one end of a pipe through the relay, as an ordinary byte stream. |

Status and usage are in the crate's README: [../README.md](../README.md).
