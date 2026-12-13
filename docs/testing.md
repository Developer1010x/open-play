# Testing

Four tiers. A green run of an upper tier means less than it sounds like, so
each is said plainly.

**Nothing has been verified between two real machines for OpenPlay (WebRTC).**
Every OpenPlay test runs inside one process or on one machine. The same holds
for Miracast. For AirPlay, transient pairing was reported working against a Mac
in issue #27 (not independently reproduced); no AirPlay or Miracast video has
been confirmed on real hardware.

## 1. Unit

Pure logic: no network, no devices.

```bash
cargo test                          # whole workspace
cargo test -p openplay-protocol     # one crate
cargo test -p openplay-protocol test_serialize_session_request   # one test
```

## 2. In-process loopback

Two real peers in one process.

- `crates/net/openplay-signaling/tests/loopback.rs`: signaling client and server.
- `crates/media/openplay-pipeline/tests/webrtc_loopback.rs`: WebRTC, video and
  video with audio, using test sources instead of the screen. Needs the GStreamer
  `nice` plugin (`gst-inspect-1.0 nice`); the test fails up front without it.

```bash
cargo test -p openplay-signaling --test loopback
cargo test -p openplay-pipeline --test webrtc_loopback
```

`cargo test --all` runs tiers 1 and 2 together.

## 3. Real desktop, one machine, by hand

Needs a real session (portal, PipeWire, GPU). These are run by hand and, where
they are tests, marked `#[ignore]`. There are few today:

```bash
# Screen or window portal: shows what the portal hands back
cargo run -p openplay-capture --example portal_probe

# Pair-setup against a real AirPlay receiver (needs one on the network)
cargo run -p openplay-airplay --example pair_probe -- 192.168.1.11:7000

# Ignored tests, once a crate has them
cargo test -p <crate> -- --ignored
```

As of this writing no `#[ignore]` test is in the tree. Add each new one to this
list with its command and what it proves.

## 4. Two real machines, by hand

Run the receiver on one machine and the sender on another, on one LAN, and
cast. This is a manual checklist, nothing automates it, and it has never been
done for any protocol. Report what happened in an issue.

## Before pushing: `scripts/check`

Runs what CI runs, in CI's order (fmt, clippy with `-D warnings`, test, release
build), so passing here means passing in CI.

```bash
scripts/check              # everything
scripts/check <crate>      # fmt, clippy and tests for the crate and its dependents
```

Or by hand:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
cargo build --release
```
