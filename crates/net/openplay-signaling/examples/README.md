# crates/net/openplay-signaling/examples

Small programs that act as a sender, for checking another implementation of the receiver against the Rust client.

| Name | What it holds |
|---|---|
| `pinned_probe.rs` | Connects with TLS pinned to a fingerprint, sends one `SessionRequest` and prints what comes back. |
| `pairing_probe.rs` | Runs a sender's whole approval handshake: pinned TLS, `SessionRequest`, the wait for Allow, then the typed code or the remembered secret. It mirrors the sender's handshake; it is not the sender's code. |

Status and usage are in the crate's README: [../README.md](../README.md).
