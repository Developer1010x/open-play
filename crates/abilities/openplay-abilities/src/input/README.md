# crates/abilities/openplay-abilities/src/input

Shared Keyboard and Mouse, and touch control: the rules on both sides, with no portal, network or window of its own.

| Name | What it holds |
|---|---|
| `mod.rs` | Module root. Says what is built, defines the session token, the epoch and the untrusted inbound event, and re-exports the types. |
| `session.rs` | The state machine of one controlling session. It is given events and a clock and answers with the events to play. |
| `host.rs` | The receiving side: the one slot for a controlling session and the one ordered path through which events are played. |
| `sender.rs` | The sending half: a switch that decides whether this device's own keyboard and mouse are being sent. |
| `keys.rs` | Which keys and buttons the receiver will play, and which chords it never will. |
| `held.rs` | What a session has pressed and not yet released. |
| `limits.rs` | Time, budgets and cool-downs. Every limit here can only refuse or end something. |
| `indicator.rs` | What the receiver must show for as long as another device can type and click here. |
| `wire.rs` | The messages on the `input` data channel. |

The threat model is in [docs/shared-input-threat-model.md](../../../../../docs/shared-input-threat-model.md).

Module list: [../README.md](../README.md).
