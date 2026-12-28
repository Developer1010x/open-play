# tools/openplay-relay

The Reach relay, a server people run themselves. A receiver parks here and gets an ID, a sender brings the ID, and the relay then copies bytes between the two. It cannot read those bytes: they are the TLS connection between sender and receiver. It has no accounts and no database, and keeps nothing on disk.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The manifest of the library and the `openplay-relay` binary. |
| `src/` | The relay: see [src/README.md](src/README.md). |
| `tests/` | Integration tests: see [tests/README.md](tests/README.md). |

Status: self-hosted only; it carries signaling and never video, and it has never been tried between two networks (`docs/relay-design.md`).

Design, limits and how to run it: [`docs/relay-design.md`](../../docs/relay-design.md). The crates beside this one: [tools](../README.md).
