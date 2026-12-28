# crates/protocols/openplay-airplay/examples

Programs to run by hand against a real AirPlay receiver on the network.

| Name | What it holds |
|---|---|
| `pair_probe.rs` | Probes a receiver: feature negotiation, then HAP pair-setup. |
| `control_probe.rs` | Goes one step further than `pair_probe`: opens the encrypted control channel and asks what the receiver exposes. |

Status and usage: [the crate README](../README.md).
