# crates/protocols/openplay-vnc/src

The source of `openplay-vnc`, a view-only VNC (RFB) client core.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list and the re-exports. |
| `viewer.rs` | Connecting, and turning the engine's events into a `Frame`. |
| `frame.rs` | The RGBA picture a VNC server's screen is decoded into. |

Status and usage: [the crate README](../README.md).
