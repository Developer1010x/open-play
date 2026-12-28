# crates/net/openplay-reach

The client side of Reach: a sender and a receiver on different networks meet
at a relay. The receiver parks at the relay and gets a Reach ID to show. The
sender gives that ID to the same relay. Both then hold the two ends of one
pipe, and the ordinary OpenPlay signaling connection (TLS, Allow, the code)
runs inside it, so the relay carries bytes it cannot read. The relay carries
signaling only, never video.

An ID only lets someone ask. It is not a password, and a relay is not
trusted: who gets on the screen is still decided by Allow and the code.

**Status:** EXPERIMENTAL, off by default; tested in one process only, never
tried between two networks.

| Name | What it holds |
|---|---|
| `Cargo.toml` | The crate manifest. The signaling, crypto and protocol crates are dev-dependencies only, for the example and the fixture writer. |
| `src/` | The crate: `ReachClient`, `ReachId`, the relay messages and `RelayStream`. |
| `examples/` | `reach_probe`, one side of a Reach session for checking another implementation against this one. |

The relay itself is [`tools/openplay-relay`](../../../tools/openplay-relay).
The receiver uses this crate from `net/reach.rs` and the sender from
`casting/openplay/reach.rs`.

How to use Reach: [docs/reach.md](../../../docs/reach.md). Design and threat
model: [docs/relay-design.md](../../../docs/relay-design.md). The other
network crates: [../README.md](../README.md).
