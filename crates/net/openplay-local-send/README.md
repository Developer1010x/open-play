# openplay-local-send

Quick Send for helper programs on the same computer. A program that has the
token may ask the OpenPlay app (`openplay-app`) to send files to an OpenPlay
receiver. It hands over bytes, never a path, and nothing is sent until a person
clicks **Send** in the OpenPlay window.

**Status:** built, off by default. Tested in one process only, never with a
real helper program. Never run on Windows.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The crate manifest. |
| `src/` | The endpoint, its rules and the client. |
| `examples/` | `send_files`, a small helper program for trying it by hand. |

The app side (the switch, the token, the question) is in
[`openplay-app`](../../apps/openplay-app/README.md). How to use it, the wire
protocol, and what it cannot defend against:
[docs/local-send.md](../../../docs/local-send.md). The other network crates:
[../README.md](../README.md).

```bash
cargo test -p openplay-local-send
```
