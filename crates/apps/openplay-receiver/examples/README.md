# crates/apps/openplay-receiver/examples

Example programs of the receiver crate, run with `cargo run -p openplay-receiver --example <name>`.

| Name | What it holds |
|---|---|
| `receiver_probe.rs` | The receiver's network side with no window, for trying a sender that is not this repository's Rust one, such as the Android share. |
| `ui_shots.rs` | Saves pictures of the window's pages at a given size, with made-up data (`--features probe`). |

For status and usage see [the crate README](../README.md).
