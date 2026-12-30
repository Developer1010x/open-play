# crates/apps/openplay-sender/src/app

The sender's egui window, `SenderApp`. Each part of the window has its own file.

| Name | What it holds |
|---|---|
| `mod.rs` | `SenderApp`: its state, its start-up and the frame loop. |
| `list.rs` | The receiver list: takes in discovery events, keeps and removes receivers, and draws one row for each. |
| `options.rs` | "Share sound too", and everything under "More options". |
| `casts.rs` | Starting, polling and stopping casts, and which cast may start. |
| `cast_view.rs` | The running casts: the box for the receiver's code, the cast cards with their figures, and the bar with the main button. |
| `add_dialog.rs` | "Not listed?", on this network: a receiver typed in by address and port. |
| `reach_dialog.rs` | "Not listed?", on another network: one cast with a Reach ID. |
| `errors.rs` | One table: what is said, and what to do next, for every reason a cast, files or the clipboard give. |
| `made_up.rs` | The window with made-up screens and casts, for the layout tests and the picture example of the PC app. |
| `actions.rs` | What shortcuts, and the PC app's tray, do on the sharing side. |
| `files.rs` | Quick Send in the window: choosing files for the receiver of a live OpenPlay cast, or for an OpenPlay receiver with no cast, and showing how the sending goes. |
| `file_dialog.rs` | The Windows "choose files" window, for Quick Send. |
| `file_dialog_macos.rs` | The macOS "choose files" window, for Quick Send: an `NSOpenPanel` shown by the app's own process, from the main thread. |
| `clipboard.rs` | Shared Clipboard in the window: "Share clipboard", "Send clipboard", and putting the receiver's text on the clipboard. |
| `link.rs` | Pick Up in the window: the box for a link on the cast card, and the receiver's link that waits for Open or Dismiss. |
| `media.rs` | "Play a file on a TV": DLNA MediaRenderers shown under the receiver list, each with a path box and Play, Pause and Stop. |

For status and usage see [the README of `src/`](../README.md).
