# crates/apps/openplay-receiver/src/net

The network side of the receiver: it advertises over mDNS, serves TLS signaling, asks a person before a sender is let in, and runs the media session. The rest are the abilities a device may ask for during a cast.

| Name | What it holds |
|---|---|
| `mod.rs` | Starts the advertiser, the signaling server and the session loop, and holds the status the window reads. |
| `gate.rs` | The two gates in front of the screen: Allow, then the code or the proof of a remembered sender. |
| `session.rs` | The session loop: signaling messages, the media session and teardown. |
| `abilities.rs` | What the window shows for touch control, Camera Link, Notice Sync and Pick Up: the one question on screen, the indicators, each phone's notices switch and the link that waits for Open. |
| `files.rs` | Quick Send, receiving side: the prompt, the `files` data channel and one transfer at a time into Downloads. |
| `clipboard.rs` | Shared Clipboard, receiving side: the question, the `clipboard` data channel and text going both ways. |
| `camera.rs` | Camera Link, receiving side: the question, the `camera` data channel and its H.264 decoded into a virtual camera (Linux). |
| `input.rs` | Touch control, receiving side: the question, the `input` data channel and its events played into the desktop: the XDG RemoteDesktop portal on Linux, `CGEventPost` on macOS (needs the Accessibility permission) and `SendInput` on Windows. On one Mac a tablet's swipes moved the pointer (29 December 2026), nothing else was tried; Windows has played no event. |
| `notices.rs` | Notice Sync, receiving side: the question, the `notices` data channel and each notice shown as a desktop notification (Linux; macOS, where a shown notice cannot be taken down; Windows, never run there by a person). |
| `link.rs` | Pick Up, receiving side: the question, the `link` data channel, one link at a time waiting for Open, and links sent from here. |
| `reach.rs` | Reach, the receiver's side: holds a place at a relay and shows its ID; a sender that brings the ID becomes one more signaling connection. |
| `reach/` | Tests of `reach.rs`. |
| `tests.rs` | Tests of the session loop without a socket: the prompt and the code, remembered senders, several senders, the files and clipboard questions, and relayed senders. |
| `tests/` | More tests of the session loop, over real data channels. |

For status and usage see [the README of `src/`](../README.md).
