# crates/core/openplay-common/src

Source of the `openplay-common` crate: configuration, paths, logging and constants shared by all OpenPlay crates.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate root. Re-exports the items below and holds shared constants such as the mDNS service types and default ports. |
| `config.rs` | `AppConfig`, the `config.toml` model: defaults, limits, loading, validation, the system overlay for a receiver, saving. Also the check of a typed STUN server. |
| `ui_settings.rs` | Saves the settings that are changed inside the app, writing only their own keys and leaving the rest of `config.toml` as the user wrote it. |
| `paths.rs` | The config directory, the data directory and the one that stays on this computer, the folder for received files, and the user's own launcher icon path. |
| `logging.rs` | `tracing` setup for the apps and for the command line. |
| `error.rs` | `OpenPlayError`, the shared error type. |
| `net.rs` | An address check shared by the sender and the receiver: whether an address is in a range a VPN hands out. |
| `console.rs` | Closes the console window that Windows opens for a program started from the Start menu. |

What each config key means to the user is in [docs/configuration.md](../../../../docs/configuration.md).

Status and usage are in the crate's README: [../README.md](../README.md).
