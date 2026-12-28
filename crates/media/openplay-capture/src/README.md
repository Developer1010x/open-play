# crates/media/openplay-capture/src

The source of `openplay-capture`. `lib.rs` picks one platform module at compile time and exports its `CaptureSession`.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, `CaptureError`, `forget_screen_choice`, `detect_session_type`, and the re-export of the platform's `CaptureSession`. |
| `portal.rs` | Linux: asks the XDG Desktop Portal for a screencast and hands out the PipeWire file descriptor and node ID. Also starts a "Second Screen" session. |
| `restore_token.rs` | Linux: stores the portal's restore token between runs, so the screen picker is not shown every time. |
| `desktop.rs` | Windows and macOS: reads the primary display's size only; GStreamer's own elements do the capture. |

Status and usage: [the crate README](../README.md).
