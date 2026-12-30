# tools/openplay-nekodrop-plugin/src

The source of the NekoDrop plugin. The binary is a thin wrapper around the library, so tests can run the same plugin between two pipes.

| Name | What it holds |
|---|---|
| `main.rs` | The `openplay-nekodrop-plugin` binary: runs the library on stdin and stdout. Reads no argument. |
| `lib.rs` | Crate header, `run`, the thread that reads NekoDrop's lines, and the log of fixed sentences. |
| `host.rs` | NekoDrop's side: the lines it sends, the events it gets, and the reader that keeps no more of a line than allowed. |
| `bridge.rs` | The one thread that turns NekoDrop's lines into OpenPlay's messages and back: connecting and trying again, receivers, sends, and the sentences for a failed send. |
| `files.rs` | Opening the files of a send (plain files only) and handing their bytes to OpenPlay piece by piece. |

Status and usage: [the crate README](../README.md).
