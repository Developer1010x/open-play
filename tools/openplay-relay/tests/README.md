# tools/openplay-relay/tests

Integration tests of the relay, on real sockets in one process.

| Name | What it holds |
|---|---|
| `relay.rs` | The relay's own behaviour: IDs, limits, closing, TLS, proxies. |
| `session.rs` | A real `SignalingServer` and a real `SignalingClient` meet at a relay. |
| `logging.rs` | What must never be in the log. |
| `common/` | Helpers shared by these tests: see [common/README.md](common/README.md). |

Status and usage: [the crate README](../README.md).
