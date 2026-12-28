# tools/openplay-relay/src

The source of the Reach relay. The binary is a thin wrapper around the library, so tests can run the same server in their own process.

| Name | What it holds |
|---|---|
| `main.rs` | The `openplay-relay` binary: reads the command line and runs the library. |
| `lib.rs` | Crate header, the module list and the re-exports. |
| `cli.rs` | The command line of `openplay-relay`, and its conversion into a `RelayConfig`. |
| `config.rs` | `RelayConfig`: the limits and timers of a relay, and their defaults. |
| `server.rs` | Sockets: accepting them, finding out what they want, and refusing them. |
| `state.rs` | Everything the relay remembers, and all its decisions. No sockets and no clock: the caller passes the time. |
| `pipe.rs` | Copies between two paired connections, without looking at what is copied. |
| `logging.rs` | What the relay writes to its log: counters, and nothing about who or what. |

Status and usage: [the crate README](../README.md).
