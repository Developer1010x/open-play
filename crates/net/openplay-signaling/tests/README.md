# crates/net/openplay-signaling/tests

Integration tests of `openplay-signaling`, all in one process.

| Name | What it holds |
|---|---|
| `loopback.rs` | `SignalingServer` and `SignalingClient` talking over a loopback TLS WebSocket: certificate, pinned handshake, WebSocket upgrade, JSON framing and message validation. |
| `streams.rs` | The server and the client over streams they did not open themselves, with an in-memory pipe in place of a relay. |

Status and usage are in the crate's README: [../README.md](../README.md).
