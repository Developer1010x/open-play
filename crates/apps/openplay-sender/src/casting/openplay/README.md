# crates/apps/openplay-sender/src/casting/openplay

Casting to an OpenPlay receiver, split by concern: reaching it, proving the code, then running the session and the abilities on top of it.

| Name | What it holds |
|---|---|
| `mod.rs` | `start_openplay_cast` and the pieces the files below share. |
| `connect.rs` | Reaching an OpenPlay receiver over TLS, pinned or not. |
| `handshake.rs` | The wait for Allow, and the proof by a typed code or a remembered secret. |
| `identity.rs` | What a receiver knows this sender by, and where pairings are remembered. |
| `session.rs` | One approved session: the media pipeline and the WebRTC offer and ICE loop. Also a session for files only (Quick Send without a cast): no media, and over when its transfer is. |
| `files.rs` | Quick Send, sending side: files the user picked go to the receiver of a live cast, or of a session for files only. |
| `clipboard.rs` | Shared Clipboard, sending side: asking the receiver, the `clipboard` data channel and text going both ways. |
| `link.rs` | Pick Up, sending side: asking the receiver, the `link` data channel, links sent and links that wait here for Open. |
| `reach.rs` | Reach, the sender's side: one cast to a receiver on another network, by an ID the user typed. |
| `reach/` | Tests of `reach.rs`. |

For status and usage see [the README of `casting/`](../README.md).
