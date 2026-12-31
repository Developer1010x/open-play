# crates/apps/openplay-app/src

The source of the `openplay` binary: the window that holds the welcome, Share and Receive pages, its command line, Remote View and the status icon.

| Name | What it holds |
|---|---|
| `main.rs` | Entry point. Opens the window with sharing and receiving in it, or hands a subcommand to `cli.rs`. |
| `cli.rs` | The command line: `openplay list`, `openplay cast --to` and `openplay view`. Finds the receiver and uses the sender library's cast functions. |
| `errors.rs` | What is said when receiving does not start or a remote screen cannot be seen. |
| `made_up.rs` | The window with made-up data, for the layout tests and `examples/ui_shots.rs`. |
| `layout_tests.rs` | Draws every page at many sizes and measures it; checks the words and the Tab key. |
| `remote_view.rs` | The Remote View window: looks at another computer's screen over VNC, view only. |
| `remote_view_model.rs` | The parts of Remote View that need no window: reading the address, choosing how to authenticate, the connection states, the banner text and sizing the picture. |
| `local_send.rs` | Quick Send from other programs on this computer: the switch and the token on the settings page, and the session after a person pressed Send. The endpoint is [`openplay-local-send`](../../../net/openplay-local-send/README.md). |
| `local_send_question.rs` | The question for such a send, and when its buttons can be pressed. |
| `shortcut_actions.rs` | Which half of the window (Share or Receive) acts on each shortcut. |
| `tray.rs` | The Linux status icon, a StatusNotifierItem over D-Bus, on its own thread. |
| `tray_native.rs` | The status icon in the macOS menu bar and the Windows task bar, through `tray-icon`, on the window's thread. |
| `tray_model.rs` | What the status icon shows and what its clicks mean, free of any tray library. |

For status and usage see [the crate README](../README.md).
