# crates/abilities/openplay-abilities/tests

Integration tests of `openplay-abilities`. The `*_fixtures.rs` files build the shared vectors under `fixtures/` at the repo root, which the Kotlin ports must also pass, and compare them with the saved files.

| Name | What it holds |
|---|---|
| `common/` | The shared test harness (`Rig`). |
| `harness.rs` | Shows the harness: what a new ability's test looks like. |
| `consent.rs` | The ability consent rules, with the fake platform. |
| `link.rs` | Pick Up: link validation and the one-at-a-time link prompt. |
| `quick_send_transfer.rs` | Quick Send: both ends against each other with no network, and one end driven by hand with frames a well-behaved peer would not send. |
| `quick_send_compression.rs` | Quick Send compression: agreeing on it, whole transfers both ways, and hand-made `0x03` frames. |
| `shared_input.rs` | Shared Keyboard and Mouse: the pure logic with a fake injector and an injected clock. |
| `shared_input_hygiene.rs` | A scan of the Shared Keyboard and Mouse source for text that must not be in it. |
| `fixtures.rs` | Vectors in `fixtures/abilities/`: the grant and prompt rules. |
| `camera_fixtures.rs` | Vectors in `fixtures/camera/`: Camera Link parameters, frame queue, session and wire bytes. |
| `input_fixtures.rs` | Vectors in `fixtures/input/`: limits, the sending switch and wire bytes. |
| `links_fixtures.rs` | Vectors in `fixtures/links/`: Shared Clipboard and Quick Send frames, file names and whole transfers. |
| `notice_fixtures.rs` | Vectors in `fixtures/notices/`: Notice Sync cleaning, sync runs and wire bytes. |
| `pickup_fixtures.rs` | Vectors in `fixtures/links/pickup.json`: Pick Up link validation and prompt runs. |

The fixture format is described in [fixtures/README.md](../../../../fixtures/README.md).

Status and usage are in the crate's README: [../README.md](../README.md).
