# crates/media/openplay-pipeline/examples

Programs to run by hand against the Android app.

| Name | What it holds |
|---|---|
| `cast_to_android.rs` | A whole OpenPlay cast to a receiver over one signaling connection: pinned TLS, the wait for Allow, the typed code, then the sender's real WebRTC offer. |
| `offer_to_android.rs` | Serves the sender's real WebRTC offer to a test peer over plain TCP, fed by `videotestsrc`. |

Status and usage: [the crate README](../README.md).
