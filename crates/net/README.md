# crates/net

The crates that find a receiver and carry signaling to it.

| Crate | What it holds |
|---|---|
| [`openplay-signaling`](openplay-signaling/README.md) | The TLS WebSocket signaling client (sender side) and server (receiver side) that exchange `SignalingMessage` values. |
| [`openplay-discovery`](openplay-discovery/README.md) | mDNS advertisement of an OpenPlay receiver, and browsing for OpenPlay, AirPlay and Miracast receivers. |
| [`openplay-reach`](openplay-reach/README.md) | The client side of Reach: a sender and a receiver on different networks meet at a relay. |
| [`openplay-local-send`](openplay-local-send/README.md) | Quick Send for helper programs on the same computer: the endpoint on 127.0.0.1 and its client. |

Status and usage are in each crate's README. The other layers:
[../README.md](../README.md).
