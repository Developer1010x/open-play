# crates/protocols/openplay-ipp/tests

Tests of the whole Print Inbox in one process.

| Name | What it holds |
|---|---|
| `loopback.rs` | A small IPP client of its own against a running `PrintInbox` over TCP on the loopback address: accept saves the exact bytes, refuse leaves nothing, busy, cooldown, cancel, a flood of questions, the gap between two questions, connection limits, and hostile HTTP and IPP requests that must raise no question. No Apple device is involved. |
