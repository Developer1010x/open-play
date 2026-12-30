# crates/net/openplay-local-send/src

Source of the `openplay-local-send` crate: Quick Send for helper programs on the same computer.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root: what it is for, what it keeps out and what it cannot, and the public names. |
| `server.rs` | `Endpoint`, the app's handle: listens on 127.0.0.1, shows the open question, takes the answer. |
| `state.rs` | The rules, with no socket and no disk: clients, receivers and their ids, the one open send, the waits after a refusal, the limits per second for the token. |
| `connection.rs` | One client's connection: its messages, the order and number of its bytes. |
| `handshake.rs` | Both ends prove that they have the token, the server first. |
| `message.rs` | The JSON messages and their limits. |
| `rate.rs` | Counts how often something happens in a second. |
| `line.rs` | Reads lines and raw bytes with a limit on each. |
| `spool.rs` | The private folder the bytes of one send wait in, and the sweep of what a killed run left. |
| `token.rs` | The token and its file. |
| `client.rs` | The client a helper program uses, with blocking sockets. |
| `tests.rs` | The endpoint over real sockets, in one process. |

Status and usage are in the crate's README: [../README.md](../README.md).
