# crates/abilities/openplay-abilities/src/quick_send

Quick Send: the rules for sending and receiving files over the `files` data channel. This crate does not carry the frames itself.

| Name | What it holds |
|---|---|
| `mod.rs` | Module root. Lists the parts and re-exports the types. |
| `name.rs` | The file-name rule for names a remote sender announces. |
| `dest.rs` | Where a received file goes: inside a base directory, never over an existing file. |
| `frame.rs` | The messages on the `files` data channel and how they are written. |
| `block.rs` | Compressed blocks (frame `0x03`): the frames, the job that compresses one, and putting one back together. |
| `transfer.rs` | The one incoming transfer and its state machine. No disk, clock or network of its own. |
| `receive.rs` | The receiving end: frames in, files on disk, frames out. |
| `send.rs` | The sending end: files on disk in, frames out, never ahead of what the receiver confirmed. |
| `channel.rs` | The `Channel` trait and `Outbox`, which keeps a frame the channel refused and sends it first next time. |

The design is in [docs/quick-send-design.md](../../../../../docs/quick-send-design.md).

Module list: [../README.md](../README.md).
