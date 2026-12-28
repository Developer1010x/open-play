# crates/apps/openplay-sender/src/casting

Everything that starts a cast. Each way of casting has its own file or folder, and `mod.rs` holds what they share.

| Name | What it holds |
|---|---|
| `mod.rs` | The shared imports and types of the cast functions, and their exports. |
| `openplay/` | Casting to an OpenPlay receiver: Allow, a code, then WebRTC. |
| `airplay.rs` | Casting the screen to an AirPlay receiver. |
| `airplay_audio.rs` | Sending only this computer's sound to an AirPlay TV or speaker (RAOP). |
| `miracast.rs` | Casting to a Miracast sink, over the network and over Wi-Fi Direct on Linux. |
| `capture.rs` | Choosing an encoder, and turning a capture into a pipeline config. |

For status and usage see [the README of `src/`](../README.md).
