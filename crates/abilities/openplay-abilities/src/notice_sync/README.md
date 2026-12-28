# crates/abilities/openplay-abilities/src/notice_sync

Notice Sync: the rules for showing a phone's notifications on this computer, with no window and no OS call of its own.

| Name | What it holds |
|---|---|
| `mod.rs` | Module root. Lists the rules and re-exports the types. |
| `notice.rs` | A notice from the phone: untrusted going in, checked coming out. |
| `apps.rs` | The per-app allow list. It starts empty. |
| `rate.rs` | A sliding window of recent times, on the caller's clock. |
| `sync.rs` | The state for one session with one device: grant check, allow list, rate limits, the bounded queue, replace and withdraw. |
| `sink.rs` | The desktop-notification service as this module needs it, with a fake. |
| `wire.rs` | The messages on the `notices` data channel. |
| `tests.rs` | Unit tests of the module. |

Module list: [../README.md](../README.md).
