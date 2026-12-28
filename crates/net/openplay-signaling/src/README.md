# crates/net/openplay-signaling/src

Source of the `openplay-signaling` crate: the TLS WebSocket transport that carries `SignalingMessage` values between sender and receiver.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Re-exports the client and server types and holds `SignalingError` and the message size limit. |
| `client.rs` | `SignalingClient`, the sender's end: connects to a receiver, or runs over a stream it is given, with a handshake timeout and keepalive pings. |
| `server.rs` | `SignalingServer`, the receiver's end: connection limits, handshake and idle timeouts, keepalive pings and a message rate limit per connection. `StreamFeed` hands it streams it did not accept itself. |

Status and usage are in the crate's README: [../README.md](../README.md).
