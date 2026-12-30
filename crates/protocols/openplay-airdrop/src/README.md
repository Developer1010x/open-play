# crates/protocols/openplay-airdrop/src

The source of `openplay-airdrop`, the receiving side of the AirDrop file protocol above the radio link.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list and the re-exports. |
| `server.rs` | `Receiver`: the TLS listeners on one interface, and the handling of `/Discover`, `/Ask` and `/Upload`. |
| `gate.rs` | The consent rule: one `Question` at a time, a permission used once, the cooldown after a refusal. |
| `upload.rs` | Unpacking an upload as it arrives: gzip, cpio, the checks on every entry, and saving without overwriting. |
| `cpio.rs` | Our own cpio reader (new and old character formats), and a writer for tests. |
| `bplist.rs` | Our own reader for the binary property list of `/Ask`, with a fixed budget of objects and bytes. |
| `message.rs` | The property lists of `/Discover` and `/Ask`. |
| `http.rs` | The small part of HTTP/1.1 that is needed, with every length bounded. |
| `limits.rs` | `Limits`: every size, count and time limit. |
| `advertise.rs` | mDNS `_airdrop._tcp`: `mdns-sd` on one interface, or the system's `dns-sd` on macOS. |

Status and usage: [the crate README](../README.md).
