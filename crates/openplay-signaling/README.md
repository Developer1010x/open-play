# openplay-signaling

WebSocket-based signalling channel for OpenPlay's native WebRTC protocol. Provides a
TLS-secured client (sender side) and server (receiver side) that exchange
`SignalingMessage` values.

> **Status: in use.** The sender uses `SignalingClient` and the receiver
> `SignalingServer`; `tests/loopback.rs` covers both over loopback TLS. The server
> accepts at most 16 connections. Both ends send a ping every 30 seconds, so a
> connection is closed after 120 seconds only if the other end has stopped
> answering.

## What it contains

**`SignalingClient`** — connects to a receiver's signalling server. `connect()` returns a pair of tokio channels: one for sending messages to the server and one for receiving messages from it. Runs two background tasks (inbound reader and outbound forwarder) that terminate when either channel is closed.

**`SignalingServer`** — binds a TLS WebSocket server. `run()` accepts connections indefinitely and routes each connection's messages through a shared channel with per-client reply senders. The receiver application creates one server and handles all incoming OpenPlay connections through it.

Both types accept a `rustls::ClientConfig` / `rustls::ServerConfig` populated from the certificates in `openplay-crypto`.

## Protocol transport

Messages are serialised to JSON text frames via `serde_json`. Binary frames and non-text frames are silently ignored. Message ordering within a single connection matches WebSocket frame order.

## Error types

`SignalingError` — `Connection`, `Tls`, `WebSocket`, `Message`, `Bind`, `Timeout`.

## Tests

```bash
cargo test -p openplay-signaling
```
