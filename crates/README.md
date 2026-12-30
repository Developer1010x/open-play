# crates

The Rust crates of OpenPlay, grouped by layer. Crate names do not depend on
the folder; the paths are set once in the root `Cargo.toml`.

| Folder | What it holds |
|---|---|
| [`core/`](core/README.md) | Configuration and paths, the signaling wire format, and the certificate, TLS and approval-code code. |
| [`net/`](net/README.md) | The signaling transport, mDNS discovery, Reach through a relay, and Quick Send for helper programs on the same computer. |
| [`media/`](media/README.md) | Screen capture, GStreamer pipelines and live captions. |
| [`protocols/`](protocols/README.md) | The other protocols: AirPlay sending and receiving, Miracast, DLNA and VNC. |
| [`abilities/`](abilities/README.md) | What a paired device may ask to do, the grants and the consent prompt. |
| [`ui/`](ui/README.md) | The common theme and widgets of the windows. |
| [`apps/`](apps/README.md) | The programs: the PC app, the sender and the receiver. |

The project is described in [../README.md](../README.md). How the crates fit
together is in [../docs/architecture.md](../docs/architecture.md).
