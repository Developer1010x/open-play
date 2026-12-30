# crates/apps/openplay-receiver/src/window

The receiver's egui window. Each page or overlay has its own file; `mod.rs` holds the window and chooses what to draw.

| Name | What it holds |
|---|---|
| `mod.rs` | `ReceiverWindow`: its state and the frame loop that picks the page. |
| `waiting.rs` | The page shown when no sender is connected, and the one shown when the network side failed. |
| `errors.rs` | The table of faults: what happened and what to do next, for each. |
| `page.rs` | What pages and questions share: the column, text sizes that grow with the window, the closed sections and the question frame, which scrolls in a low window. |
| `scenes.rs` | Every page and question with made-up data, for the layout tests and `examples/ui_shots.rs`. Feature `probe` or tests only. |
| `page_tests.rs` | Draws the scenes from 480x360 to 3840x2160 and checks that nothing is cut off, overlaps or cannot be reached. |
| `prompt.rs` | The consent prompt and the code page. |
| `question.rs` | The single slot that decides which question is on screen, so one visible question is not replaced by another. |
| `video.rs` | The senders' video: the grid of tiles, the controls over it (spotlight, remove, draw) and the stats. |
| `layout.rs` | Where each sender's tile goes: an even grid, or one large tile with the others in a strip. |
| `annotate.rs` | What the person at the board controls: which sender is shown large, and the lines drawn over the video. |
| `annotate/` | Shape tidying for drawn strokes, and the shared drawing vectors. |
| `actions.rs` | What shortcuts, and the PC app's tray, do on the receiver's window. |
| `files.rs` | Quick Send on screen: the two questions, the progress and where the files went. |
| `clipboard.rs` | Shared Clipboard on screen: the question, the "Send clipboard" button and putting received text on the clipboard. |
| `phone.rs` | Touch control, Camera Link and Notice Sync on screen: the question, the indicators with their Stop buttons and the notices switch. |
| `link.rs` | Pick Up on screen: the link that waits for Open or Dismiss, and the box for a link to send. |
| `reach.rs` | Reach on screen: the switch with its notice, and the ID to give away. |
| `room.rs` | Room mode: the window stays fullscreen until an admin types the PIN, and the waiting page dims when nobody is near. |
| `apple.rs` | "Receive from iPhone or Mac": the switch and status for the vendored UxPlay. |
| `apple_rx.rs` | The switch, the Allow prompt, the code and the picture for OpenPlay's own AirPlay receiver. |
| `captions.rs` | The caption toggle and the caption band over a tile. Built with the `captions` feature. |
| `netaddr.rs` | Finds a VPN address to show on the waiting page. |

For status and usage see [the README of `src/`](../README.md).
