# crates/apps/openplay-sender/src

The source of the sender: the library (the window, the receiver list and the casting code) and the `openplay-sender` binary.

| Name | What it holds |
|---|---|
| `lib.rs` | The library root: declares the modules and exports what the binary and the PC app use. |
| `main.rs` | The `openplay-sender` binary: command line, config, GStreamer start, then the window. |
| `app/` | The egui window, `SenderApp`, one file per part. |
| `casting/` | Everything that starts a cast, one file for each way of casting. |
| `control.rs` | What the window and a running cast share: Stop, the time limit, the approval code and the live figures. |
| `pick_up.rs` | What the window and a running cast share about Pick Up: whether it is on, the link to send and the link that waits for Open. |
| `receiver_list.rs` | A receiver as the sender knows it, whatever its protocol and however it was found or added, and the cleaning of names from the network. |
| `remembered.rs` | Receivers the user added by address, kept across restarts in a JSON file that holds no secret. |
| `awake.rs` | Keeps the computer awake while it casts by holding back the idle timer (Linux, macOS; Windows by code, never run there). |
| `dnd.rs` | Do Not Disturb while casting: pauses the sender's own desktop notifications and puts them back when the last cast ends. |

For status and usage see [the crate README](../README.md).
