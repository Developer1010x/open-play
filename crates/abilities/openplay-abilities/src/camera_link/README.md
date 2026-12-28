# crates/abilities/openplay-abilities/src/camera_link

Camera Link: the rules for using a phone as this computer's webcam. No network and no real camera call is made here.

| Name | What it holds |
|---|---|
| `mod.rs` | Module root. Describes the session and its rules, and re-exports the types. |
| `device.rs` | The virtual camera: its path, the policy that decides which device may be opened, and a fake camera. |
| `params.rs` | Stream parameters announced by the phone, and their checks. |
| `queue.rs` | The bounded frame queue that drops the oldest frame, and the watchdog on size, rate and stalls. |
| `session.rs` | The one camera session and its state machine. |
| `wire.rs` | The messages on the `camera` data channel. |

Module list: [../README.md](../README.md).
