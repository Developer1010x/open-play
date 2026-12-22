# Architecture

OpenPlay is a flat Cargo workspace of twenty-two crates. Four are programs (one of
them, `openplay-relay` in `tools/`, is a relay you host yourself) and each
library is used by at least one of them, except `openplay-crypto-jni`, which
is for the Android app, `openplay-airplay-rx`, which is not wired yet, and
`uxplay-ref` in `tools/`, which only tests compile. `openplay-app` (binary `openplay`, the PC
app) uses `openplay-sender` and `openplay-receiver` as libraries.

For what actually works today versus what is merely connected, see the Status
section of the [README](../README.md). This document describes the shape of the
code. All three casting paths are wired and none is confirmed in the field.

## Crate graph

Arrows are dependencies the code actually uses today.

```
openplay-sender (bin)                     openplay-receiver (bin)
      │                                             │
      ├── app/, receiver_list.rs                    ├── app.rs, window/
      └── casting/, control.rs                      └── net/
      │                                             │
      ▼                                             ▼
 openplay-airplay   openplay-capture         openplay-discovery
 openplay-miracast  openplay-discovery       openplay-signaling
 openplay-dlna
 openplay-pipeline  openplay-signaling       openplay-protocol
 openplay-protocol  openplay-crypto          openplay-crypto
 openplay-ui                                 openplay-pipeline
      │                                      openplay-ui
      └── openplay-common                    openplay-common
```

In the receiver, `net/` owns mDNS advertisement, the TLS signalling server and
the session loop.

Only `openplay-capture` is asymmetric: the sender captures a screen, the
receiver displays one, so the receiver does not depend on it.

| Crate | Owns |
|---|---|
| `openplay-app` | Program `openplay`. The PC app: Share and Receive pages in one window |
| `openplay-sender` | Program and library. egui UI, receiver list, `casting/` for all three protocols (one file each; `openplay/` split by concern), `control.rs` (stop, time limit, code, live numbers) |
| `openplay-receiver` | Program and library. egui window (waiting, prompt, code, video) plus `net/` — advertisement, signalling server, session loop |
| `openplay-ui` | Theme and widgets of the windows, shortcuts, settings page, opening animation and app icon. egui and `openplay-common` |
| `openplay-airplay` | AirPlay: HAP pairing, SRP, NTP, mirror stream, TLV8. Also `fairplay.rs`, which has no callers |
| `openplay-airplay-rx` | OpenPlay's own AirPlay *receiver* (iPhones and Macs cast to OpenPlay): a Rust port of UxPlay 1.73.7, FairPlay included (maintainer decision of 22 Dec 2026 in `docs/crypto.md`). Not wired into the receiver yet; never tried with an Apple device. See `docs/airplay-rust-receiver.md` |
| `uxplay-ref` | In `tools/`, test-only: UxPlay's C compiled so the Rust port can be compared with it byte for byte. Never linked into a program |
| `openplay-miracast` | Miracast/WFD: RTSP, WFD params, Wi-Fi Direct (Linux) |
| `openplay-dlna` | Play a file on a UPnP/DLNA TV: SSDP search, device description, AVTransport SOAP, and a one-file HTTP server with Range support. Used by the sender's `app/media.rs`. Not tried on a real TV |
| `openplay-pipeline` | GStreamer pipeline construction, encoder probing, and `webrtc.rs` — SDP and trickle ICE over `webrtcbin` |
| `openplay-signaling` | TLS WebSocket signalling client and server |
| `openplay-reach` | Reach (EXPERIMENTAL): pairing with a receiver on another network through a relay. Reach ID, relay messages, `ReachClient` |
| `openplay-relay` | In `tools/`: the self-hosted Reach relay. Pairs by ID and copies bytes it cannot read. See `docs/relay-design.md` |
| `openplay-discovery` | mDNS advertisement and browsing |
| `openplay-protocol` | `SignalingMessage` wire format and connection state machines. The messages are used; **the state machines still have no callers** |
| `openplay-crypto` | Certificate lifecycle, `tls.rs` (server, pinned and unpinned client configs) and `pairing.rs` (SPAKE2 code, remembered devices) |
| `openplay-crypto-jni` | `pairing.rs` compiled in with `#[path]`, a handle-based facade and JNI functions for the Android app (#184). Host-tested and called from a desktop JVM; never built for Android |
| `openplay-capture` | Screen capture abstraction |
| `openplay-common` | `AppConfig`, XDG paths, logging, shared constants |
| `openplay-abilities` | Abilities, grants and the ability consent prompt; OS service traits with fakes. No caller yet |

Internal dependencies are declared once in the root `Cargo.toml` under
`[workspace.dependencies]` and referenced as `{ workspace = true }`. When adding
or moving a crate, edit only the root manifest.

## The three casting paths

OpenPlay supports three protocols, and they share less than you might expect.
Only capture and encoding are common; discovery, session setup and transport
all differ.

```
                    ┌─────────────────────────────┐
                    │  CaptureSession (capture)   │
                    │  XDG Portal → PipeWire fd   │
                    └──────────────┬──────────────┘
                                   │ CaptureConfig
                    ┌──────────────▼──────────────┐
                    │  probe_best_encoder()       │
                    │  VA-API / NVENC / VT / MF   │
                    │  → x264 fallback            │
                    └──────────────┬──────────────┘
          ┌────────────────────────┼────────────────────────┐
          ▼                        ▼                        ▼
   AirPlaySender-           MiracastSender-           SenderPipeline
   Pipeline                 Pipeline                  (WebRTC)
          │                        │                        │
   H.264 NAL units          RTP/MPEG2-TS over UDP     GStreamer webrtcbin
   over mirror stream       to negotiated port        via SDP + ICE
```

The three protocol paths are documented in detail in
[protocols.md](protocols.md).

**Sound is OpenPlay only.** The sender can add an Opus track, taken with
`pulsesrc` from the monitor of the default output, to `SenderPipeline`
(`attach_audio`). `ReceiverPipeline` plays it with `autoaudiosink`. It is off by
default and captured only on Linux. The AirPlay and Miracast pipelines are video
only. `openplay-miracast` has a `WfdAudioCodecs` type, but M4 sends no audio
parameter.

## Key design patterns

These are the conventions that are easy to violate by accident.

### Encoder probing is always runtime

`probe_best_encoder()` in `pipeline/encoder.rs` queries the GStreamer registry
and, for each candidate, additionally tries to *instantiate* it — a factory can
be registered but fail to build when the underlying hardware is absent. Platform
candidate order is VA-API (`vah264enc`, `vah264lpenc`, `vaapih264enc`) → NVENC on Linux, VideoToolbox on macOS, Media
Foundation → NVENC on Windows, with x264 as the universal fallback.

**Never hardcode an encoder type.** The one legitimate bypass is
`force_sw_encode` in the config, which is handled by `select_encoder()` in
`sender/src/casting/capture.rs` and exists for debugging hardware-encoder problems.

### Session events travel over channels

`AirPlaySession` and `MiracastSession` both report status back to the casting
loop through a `tokio::sync::mpsc` channel of session events. There is **no
shared type** — each crate defines its own, and they differ in what `Ready`
carries:

```rust
// openplay-miracast/src/session.rs
pub enum SessionEvent {
    Ready { width: u32, height: u32, fps: u32, rtp_port: u16, sink_addr: SocketAddr },
    Ended(Option<MiracastError>),
}

// openplay-airplay/src/session.rs — Ready carries nothing
pub enum SessionEvent {
    Ready,
    Ended(Option<AirPlayError>),
}
```

The Miracast path must await `Ready` before constructing its pipeline, because
the sink's RTP port is not known until M1–M7 completes. The negotiated width,
height and framerate are carried in `Ready` too, but `casting/` does not apply
them: the pipeline encodes at the capture size. On the AirPlay path `Ready` only
signals that the mirror stream is open. Either way, a session that ends without
ever emitting `Ready` is a failed handshake.

### Capture is a Linux implementation behind a cross-platform type

`CaptureSession` in `openplay-capture` wraps platform-specific capture. On Linux
it uses `ashpd` to request a PipeWire screencast through the XDG Desktop Portal,
then exposes a file descriptor and a PipeWire node ID that GStreamer's
`pipewiresrc` consumes.

On macOS and Windows there is no portal: `CaptureSession` in `desktop.rs` only
reports a display size, and capture itself is left to GStreamer's own elements —
`d3d11screencapturesrc` on Windows, `screencapturesrc` (GStreamer 1.22+) or
`avfvideosrc` on macOS, selected in `pipeline/encoder.rs`. Neither has been
exercised, so treat them as untested rather than working. See the README Status
section.

On Linux the portal lets the user pick a screen or a single window. A portal
which cannot share windows is asked for screens only.

The display size on the other platforms comes from `query_primary_display_size()`:
`GetSystemMetrics` on Windows and CoreGraphics (pixel dimensions) on macOS, with
1920x1080 as the fallback if the query fails.

`CaptureConfig` (`pipeline/capture_config.rs`) carries the node ID, fd,
resolution and framerate into the pipeline constructors.

### Platform gating

Two things are Linux-only and must stay behind `#[cfg(target_os = "linux")]`:

- Miracast Wi-Fi Direct (`miracast/wifi_direct.rs`, and the Wi-Fi Direct code
  paths in `miracast/session.rs`), which talks to wpa_supplicant over D-Bus
- PipeWire capture

Gating a module is not enough — every import and every caller needs gating too,
including helper imports that only the gated code uses. This is what issue #6
was: `wifi_direct` was correctly gated in `lib.rs` but imported unconditionally
in `session.rs`, so the crate did not compile off Linux for months without
anyone noticing.

CI guards this with a `cross-platform-check` job on macOS and Windows, and an
`MSRV` job. Both check `--workspace` minus `openplay-pipeline`, `-sender` and
`-receiver`, so they cover every crate that builds without GStreamer or PipeWire
— today `openplay-common`, `-protocol`, `-crypto`, `-capture`, `-discovery`,
`-signaling`, `-airplay`, `-miracast`, `-dlna` and `-abilities` — and a new crate is picked up
automatically. The macOS job then installs GStreamer and runs `cargo check` on
the other three as well. On Windows the `Windows build and test` job installs
GStreamer, builds every crate and runs all the tests.

These crates cannot be usefully cross-checked from Linux with
`cargo check --target`: `ring` and `aws-lc-sys` compile C that a Linux `cc` will
not build for those hosts, so such a run fails for reasons unrelated to the
code. Native runners are the only reliable signal.

### Configuration is validated once, after overrides

`AppConfig::load_or_create_at()` writes defaults on first run, then validates.
Both binaries call it and then call `validate()` **again** after applying CLI
overrides, because `--port 0` and `--name ""` bypass the first check. See
[configuration.md](configuration.md).

## The OpenPlay/WebRTC path

This is the native protocol, used by both programs. Nothing in the repository
records it working between two machines, and the automated tests all run in one
process. Read this as "here is the call path", not "here is a proven feature".

### Receiver: `receiver/src/net/`

`net::start` runs before the window opens, and returns a `NetHandle` which the
window holds till the process ends. In order:

1. `CertificateManager::load_or_generate(data_dir)`.
2. `ReceiverAdvertiser::new(...)`, inside `runtime.enter()` because the mDNS
   daemon needs a reactor. Advertising comes first, because the fingerprint in
   the TXT record must match the certificate the server will present.
3. `SignalingServer::bind` on `[::]:port`, falling back to `0.0.0.0`.
4. A `SessionLoop` task, which owns all session state and handles one message at
   a time.

A failed advertisement is not fatal. The window says so, and the sender can add
the receiver by IP address. A failed bind is fatal.

### Sender: `sender/src/casting/openplay/`

`start_openplay_cast` is called from the `Protocol::OpenPlay` arm of
`sender/src/app/casts.rs`.

- A **discovered** receiver must publish a fingerprint, and the connection is
  pinned to it (`client_config_pinned`). There is no fallback.
- A receiver **added by address** has none. `client_config_unpinned` accepts the
  certificate and records its fingerprint; the code exchange then proves it.

It captures the screen, connects to each address in turn (five seconds each),
sends `SessionRequest` and goes through approval. It builds `SenderPipeline` only
after `SessionAccept`. `drive_session` then passes SDP and ICE both ways, sends a
`Ping` every second, and updates the live numbers. If an approved session is
lost, the sender reconnects (waiting up to 10 seconds between tries) till Stop is
pressed. Allow is needed again each time.

### Approval

Two gates, in this order:

1. **Allow.** `handle_session_request` sets `Status::PendingConsent` and stops.
   The decision carries the `ConnectionId` of the prompt, so it cannot land on a
   different sender.
2. **Proof.** A new device gets a 6-digit code on screen (`ShowingCode`) and
   answers it by SPAKE2 (`PairingChallenge`, `PairingResponse`,
   `PairingConfirm`). A remembered device proves its stored secret instead
   (`AuthChallenge`, `AuthResponse`, `AuthConfirm`).

The certificate fingerprint is mixed into both. A wrong code ends the request
(`WrongCode`), so each guess costs one Allow. The sender refuses a
`SessionAccept` which comes without the receiver's proof. Details are in
[crypto.md](crypto.md#the-approval-code).

One session runs at a time. A second sender, even while a prompt or code is on
screen, is refused as `Busy`. Only the connection which owns a session may end
it.

### Keepalive

Both ends send a WebSocket ping every 30 seconds
(`signaling/src/client.rs` and `server.rs`). The server still closes a connection
which stays silent for 120 seconds, that is, one which does not even answer the
pings. This fixed an earlier fault where every cast ended after two minutes.
There is no time limit on a cast unless the user sets one in the sender.

### `pipeline/webrtc.rs`

`WebRtcPeer` drives offer and answer on `webrtcbin` and turns its signals into
`WebRtcEvent`s. Three rules are easy to break:

- **The channel is unbounded on purpose.** The events come on GStreamer
  streaming threads. `UnboundedSender::send` needs no reactor;
  `Sender::blocking_send` panics inside a runtime thread.
- **Exactly one peer offers.** `Role::Offerer` makes the offer on
  `on-negotiation-needed`; `Role::Answerer` only answers.
- **The pipeline must be playing before negotiation**, or no ICE candidates are
  produced.

No STUN or TURN server is configured, so only host candidates are gathered. This
is on purpose. Only a Reach cast through a relay calls
`WebRtcPeer::set_stun_server`, and only with a server the user typed.

### `webrtcbin` needs the `nice` plugin

Without it, `webrtcbin` gets created and then refuses every `sink_%u` pad
request. See [install.md](install.md#the-nice-plugin-specifically).

### What covers it, and what does not

- `crates/net/openplay-signaling/tests/loopback.rs` — over real loopback TLS: a full
  exchange, a wrong pin, invalid messages, and the keepalive and idle timers.
- `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` — two `webrtcbin`s in one
  process, video alone and video with sound. It uses a test-source **look-alike**
  of `SenderPipeline`, because the real one needs a desktop portal and a click.
- `crates/core/openplay-crypto/tests/tls_handshake_test.rs` — pinning.
- Unit tests in `crypto/src/pairing.rs`, `receiver/src/net/` and
  `sender/src/casting/openplay/handshake.rs` — the code, remembered devices and refusals.

Not covered: two machines, a real network, mDNS between hosts, and the real
capture-fed sender pipeline. `SenderStateMachine` and `ReceiverStateMachine` are
still not used by either program. For the message list see
[protocols.md](protocols.md#openplay-webrtc).
