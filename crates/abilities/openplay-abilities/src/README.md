# crates/abilities/openplay-abilities/src

Source of the `openplay-abilities` crate: what a paired device may ask to do, the grants, the consent prompt, and the rules of each ability.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Names the modules and re-exports the main types. |
| `ability.rs` | The `Ability` enum: what a paired device can ask to do. |
| `grants.rs` | Grants per device and ability, and the one consent prompt that may be on screen. |
| `link.rs` | Pick Up: checks a link from another device and holds the one link waiting for a person's answer; and one end of the `link` data channel. |
| `clipboard.rs` | Shared Clipboard: decides whether copied text may leave this device and whether arrived text may be written here. |
| `clipboard/` | The frames on the `clipboard` data channel and one end of that channel. |
| `quick_send/` | Quick Send: file names, destinations, frames and both ends of a file transfer. |
| `camera_link/` | Camera Link: the rules for using a phone as this computer's webcam. |
| `input/` | Shared Keyboard and Mouse, and touch control: the session rules and the `input` channel messages. |
| `notice_sync/` | Notice Sync: the rules for showing a phone's notifications here. |
| `platform/` | One small trait per OS service an ability needs, with fakes and the Linux, macOS and Windows implementations. |

Status and usage are in the crate's README: [../README.md](../README.md).
