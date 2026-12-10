# Requirements

## Purpose

Cast a computer screen over the local network to a display, without proprietary
software or a cloud account: to an AirPlay receiver, to a Miracast sink, or to
another machine running OpenPlay.

## Users

- A person who wants to show their screen on a TV, projector or second computer
  on the same network. They use `openplay-sender`.
- A person in front of an OpenPlay receiver, who decides whether a cast may be
  shown. They use `openplay-receiver`.
- Contributors and packagers.

## Functional requirements

"Implemented" means the code does it. It does not mean it has been tried against
real hardware. "Partial" means part of the requirement is missing or a known
defect affects it. Paths are relative to `crates/`.

| ID | Requirement | Status | Where in the code |
|---|---|---|---|
| F1 | Find AirPlay receivers over mDNS | Implemented | `openplay-discovery/src/airplay_browser.rs` |
| F2 | Find Miracast sinks over mDNS | Partial: a sink found this way is not removed from the list when it disappears (the list key and the "lost" name differ) | `openplay-discovery/src/miracast_browser.rs`, `openplay-sender/src/receiver_list.rs` |
| F3 | Find Miracast sinks over Wi-Fi Direct (Linux) | Implemented, never tried against a real sink | `openplay-miracast/src/wifi_direct.rs` |
| F4 | Find OpenPlay receivers over mDNS | Implemented | `openplay-discovery/src/advertiser.rs`, `browser.rs` |
| F5 | Add a receiver by address | Partial: AirPlay and Miracast only | `openplay-sender/src/app.rs` |
| F6 | Capture the screen on Linux and remember the chosen monitor | Implemented | `openplay-capture/src/portal.rs`, `restore_token.rs` |
| F7 | Capture the screen on macOS and Windows | Partial: GStreamer source elements are selected, never run | `openplay-capture/src/desktop.rs`, `openplay-pipeline/src/encoder.rs` |
| F8 | Encode H.264 in hardware, with a software fallback | Implemented | `openplay-pipeline/src/encoder.rs` |
| F9 | Cast to an OpenPlay receiver | Partial: the idle timeout is expected to end a cast after about two minutes | `openplay-sender/src/casting.rs`, `openplay-receiver/src/net.rs`, `openplay-signaling/src/server.rs` |
| F10 | Cast to a Miracast sink | Partial: negotiated resolution not applied; pipeline has no format or rate conversion | `openplay-miracast/src/`, `openplay-pipeline/src/miracast_sender_pipeline.rs` |
| F11 | Cast to an AirPlay receiver that needs no authentication | Partial: pipeline has no format or rate conversion; unconfirmed on hardware | `openplay-airplay/src/session.rs`, `openplay-pipeline/src/airplay_sender_pipeline.rs` |
| F12 | Cast to an AirPlay receiver that needs authentication | Not implemented: transient pairing exists, video over the encrypted channel does not | `openplay-airplay/src/session.rs`, `control_channel.rs`, `mirror_stream.rs` |
| F13 | Ask the receiving user to allow or deny each cast | Implemented | `openplay-receiver/src/net.rs`, `window.rs` |
| F14 | Pair and authenticate OpenPlay devices | Not implemented: messages are defined only | `openplay-protocol/src/message.rs` |
| F15 | Stop a cast from the sender | Implemented | `openplay-sender/src/casting.rs` (`CastStopHandle`) |
| F16 | Audio | Not implemented | None |
| F17 | Receive AirPlay or Miracast | Not implemented | None |
| F18 | Configure name, port, bitrate, frame rate, software encoding and protocols | Implemented; the OpenPlay receiver's bitrate is reported to the sender but not applied | `openplay-common/src/config.rs` |

## Non-functional requirements

| ID | Requirement | How it is checked |
|---|---|---|
| N1 | Nothing is displayed on a receiver without the user's consent | Unit tests in `openplay-receiver/src/net.rs` cover a second sender while a prompt is open and a sender that disconnects; the Allow path is checked by reading the code |
| N2 | OpenPlay signalling is encrypted and pinned to the advertised certificate | `openplay-crypto/tests/tls_handshake_test.rs`, `openplay-signaling/tests/loopback.rs` |
| N3 | The private key and restore token are readable by their owner only (Unix) | Unit tests in `openplay-crypto/src/certs.rs` and `openplay-capture/src/restore_token.rs` |
| N4 | Messages from the network are bounded in size and validated | `SignalingMessage::validate`, `openplay-protocol/tests/protocol_test.rs`, `openplay-signaling/tests/loopback.rs` |
| N5 | Casts stay on the local network (no STUN or TURN server configured) | Code review of `openplay-pipeline/src/webrtc.rs`; no automated check |
| N6 | Invalid configuration is reported at start-up | `openplay-common/tests/config_test.rs` |
| N7 | Builds with Rust 1.88 | `MSRV` CI job (crates without GStreamer or PipeWire only) |
| N8 | Portable crates compile on macOS and Windows | `cross-platform-check` CI job |
| N9 | No formatting or lint warnings | `cargo fmt --check` and `cargo clippy -D warnings` in CI |
| N10 | Low latency | Encoders and queues are configured for it; **not measured** |

## Environment

- Rust 1.88 or later.
- GStreamer 1.22 or later, with the base, good, bad, ugly and libav plugins and
  the `nice` plugin from libnice.
- Linux: PipeWire, the GStreamer PipeWire plugin and XDG Desktop Portal with a
  backend. Wi-Fi Direct also needs `wpa_supplicant` with D-Bus and membership of
  the `netdev` group.
- A local network on which mDNS (UDP 5353) works. OpenPlay signalling uses TCP
  7290 by default.

See [install.md](install.md) for packages.

## Out of scope

- FairPlay, and therefore receivers that require it. See
  [crypto.md](crypto.md#decision-fairplay-will-not-be-implemented-here).
- Casting across the internet (no STUN, TURN or cloud service).
- Capturing individual windows.
- CarPlay.
