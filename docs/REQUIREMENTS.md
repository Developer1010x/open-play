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
| F5 | Add a receiver by address | Implemented for all three | `openplay-sender/src/app/add_dialog.rs` |
| F6 | Capture a screen or one window on Linux and remember the choice | Implemented; a portal which cannot share windows offers screens only | `openplay-capture/src/portal.rs`, `restore_token.rs` |
| F7 | Capture the screen on macOS and Windows | Partial: GStreamer source elements are selected, never run | `openplay-capture/src/desktop.rs`, `openplay-pipeline/src/encoder.rs` |
| F8 | Encode H.264 in hardware, with a software fallback | Implemented | `openplay-pipeline/src/encoder.rs` |
| F9 | Cast to an OpenPlay receiver | Implemented; no cast between two machines on record | `openplay-sender/src/casting/openplay/`, `openplay-receiver/src/net/` |
| F10 | Cast to a Miracast sink | Partial: negotiated resolution not applied; never tried on a real sink | `openplay-miracast/src/`, `openplay-pipeline/src/miracast_sender_pipeline.rs` |
| F11 | Cast to an AirPlay receiver that needs no authentication | Implemented, not confirmed on hardware (pairing alone was reported working in #27, which is not this feature) | `openplay-airplay/src/session.rs`, `openplay-pipeline/src/airplay_sender_pipeline.rs` |
| F12 | Cast to an AirPlay receiver that needs authentication | Not implemented: transient pairing exists (reported working against a Mac in #27, not independently reproduced); video over the encrypted channel does not ([#66](https://github.com/Developer1010x/open-play/issues/66)). FairPlay is not in OpenPlay's AirPlay sender | `openplay-airplay/src/session.rs`, `control_channel.rs`, `mirror_stream.rs` |
| F13 | Ask the receiving user to allow or deny each OpenPlay cast | Implemented | `openplay-receiver/src/net/gate.rs`, `window/prompt.rs` |
| F14 | Check a new OpenPlay sender with a 6-digit code, and remember devices | Implemented | `openplay-crypto/src/pairing.rs`, `receiver/src/net/`, `sender/src/casting/openplay/handshake.rs` |
| F15 | Stop a cast from the sender | Implemented | `openplay-sender/src/control.rs` (`CastControl`) |
| F16 | Optional time limit; no limit by default (all protocols) | Implemented | `openplay-sender/src/control.rs`, `app/options.rs` |
| F17 | Share sound too | OpenPlay only, off by default. From Linux; from Windows by code (WASAPI loopback), never run on a Windows computer; not from macOS (the option is not shown there). AirPlay: sound without the screen only ("Sound only", F23). Miracast: not implemented | `openplay-pipeline/src/sender_pipeline.rs`, `receiver_pipeline.rs` |
| F18 | Crop the picture and choose a quality preset | Crop and 720p scaling are OpenPlay only; preset bitrate and frame rate apply to all | `openplay-sender/src/app/options.rs`, `openplay-pipeline/src/capture_config.rs` |
| F19 | Reconnect after a lost OpenPlay session | Implemented; Allow is asked again | `openplay-sender/src/casting/openplay/mod.rs` |
| F20 | Receiver fullscreen and stats; sender live numbers | Implemented | `openplay-receiver/src/window/video.rs`, `openplay-sender/src/app/cast_view.rs` |
| F20a | Receiver presenter control (spotlight one sender, swap, even grid, remove) and drawing over the video (colours, undo, clear); receiver-local, nothing sent or saved | Implemented; unit-tested layout and strokes, not tested on a real touch board | `openplay-receiver/src/window/layout.rs`, `annotate.rs`, `video.rs` |
| F21 | Receive AirPlay or Miracast | Not implemented | None |
| F22 | Configure name, port, bitrate, frame rate, software encoding and protocols | Implemented; the OpenPlay receiver's bitrate is reported to the sender and caps its bitrate hints, but the sender does not start at it | `openplay-common/src/config.rs` |
| F23 | "Sound Only" casting | To AirPlay (classic RAOP) from Linux: implemented, **not tested against real AirPlay hardware**; refuses FairPlay, password and pairing receivers. To OpenPlay (Linux sender): built, tier-2 tested in-process, **never tried between two machines** | `openplay-airplay/src/raop/`, `openplay-pipeline/src/airplay_audio_pipeline.rs`, `openplay-sender/src/casting/airplay_audio.rs` |
| F24 | "Second Screen": extend the desktop to the receiver | Partial: capture of a virtual monitor and a sender option exist (Linux, GNOME, OpenPlay receivers only); one hand run from an Ubuntu GNOME laptop to one Android tablet on 25 December 2026 (#189, no photo, delay not measured), never to a desktop receiver. From a Mac, EXPERIMENTAL (private Apple classes): one Mac cast its extra display to one Android tablet on 31 December 2026, started from the command line and from a test program, not from the sender window by a person | `openplay-capture/src/portal.rs`, `openplay-capture/src/virtual_display.rs`, `openplay-sender/src/app/options.rs` |
| F25 | Pause the sender's notifications while casting, restore them after; on by default | Implemented for KDE Plasma and GNOME, never tried on a real desktop; other desktops, macOS and Windows do nothing | `openplay-sender/src/dnd.rs`, `app/casts.rs`, `app/options.rs` |
| F26 | Adapt an OpenPlay cast's bitrate to the network | Implemented: the receiver sends `BitrateHint` from loss and jitter, the sender changes the live encoder bitrate; never tried on a real lossy network | `openplay-pipeline/src/bitrate.rs`, `receiver/src/net/session.rs`, `sender/src/casting/openplay/session.rs` |
| F27 | Room mode for boards: locked fullscreen behind an admin PIN, large waiting page that dims when idle, system-wide `/etc/openplay/receiver.toml` (Linux) that wins over the user's config, autostart entry | First slice built; config overlay and lock logic unit-tested; not tested on a real board. Never accepts a sender: Allow and the code are unchanged | `openplay-receiver/src/window/room.rs`, `window/mod.rs`, `window/waiting.rs`, `openplay-common/src/config.rs`, `data/autostart/` |

## Non-functional requirements

| ID | Requirement | How it is checked |
|---|---|---|
| N1 | Nothing is displayed on an OpenPlay receiver without Allow and a proof (code or remembered secret) | Unit tests in `openplay-receiver/src/net/tests.rs` and `openplay-sender/src/casting/openplay/handshake.rs` |
| N2 | OpenPlay signalling is encrypted and pinned to the advertised certificate | `openplay-crypto/tests/tls_handshake_test.rs`, `openplay-signaling/tests/loopback.rs` |
| N3 | The private key, restore token and paired-device files are readable by their owner only (Unix) | Code in `openplay-crypto/src/certs.rs`, `pairing.rs` and `openplay-capture/src/restore_token.rs`; key and token have unit tests |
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
  the `netdev` group. Sharing sound needs PulseAudio or `pipewire-pulse`, and the
  Opus and PulseAudio GStreamer elements.
- A local network on which mDNS (UDP 5353) works. OpenPlay signalling uses TCP
  7290 by default.

See [install.md](install.md) for packages.

## Out of scope

- FairPlay, and therefore receivers that require it. See
  [crypto.md](crypto.md#decision-fairplay-will-not-be-implemented-here).
- Casting across the internet (no STUN, TURN or cloud service).
- CarPlay.
