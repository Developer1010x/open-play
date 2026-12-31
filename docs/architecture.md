# Architecture

OpenPlay is one Cargo workspace of twenty-seven crates: twenty-four in folders by
layer under `crates/`, and three in `tools/`. Five are programs (two of
them are in `tools/`: `openplay-relay`, a relay you host yourself, and
`openplay-nekodrop-plugin`, which the Windows app NekoDrop runs) and each
library is used by at least one of them, except `openplay-crypto-jni` and
`openplay-airplay-rx-jni`, which are for the Android app,
`openplay-airdrop` and `openplay-ipp` ("Print Inbox"), which no program calls yet, and
`uxplay-ref` in `tools/`, which only tests compile. `openplay-app` (binary `openplay`, the PC
app) uses `openplay-sender` and `openplay-receiver` as libraries.

For what actually works today versus what is merely connected, see the Status
section of the [README](../README.md). This document describes the shape of the
code.

A path that is wired is not a path that was seen working. OpenPlay casts between
two computers were made by hand in December 2026, without a full record; no Miracast
cast and no AirPlay cast to a real device is on record.

## Crate graph

Who uses whom among the programs (from the `Cargo.toml` files; the full table with
every internal dependency is in
[features-map.md](features-map.md#how-to-change-one-module-without-breaking-the-rest)):

```
openplay-app (program `openplay`)
  ├── openplay-sender      Share: the receiver list and every cast
  ├── openplay-receiver    Receive: the prompt, the code and the picture
  ├── openplay-vnc         Remote view
  ├── openplay-local-send  Quick Send from other programs
  └── -capture  -common  -crypto  -discovery  -pipeline  -ui

openplay-sender                          openplay-receiver
  ├── app/, receiver_list.rs               ├── app.rs, window/
  └── casting/, control.rs                 └── net/, uxplay.rs, airplay_rx.rs
  only here:                               only here:
    -capture  -airplay                       -airplay-rx
    -miracast -dlna                          -captions (feature `captions`)

  both: -abilities  -common  -crypto  -discovery  -pipeline
        -protocol   -reach   -signaling  -ui
```

In the receiver, `net/` owns the TLS signalling server, the mDNS advertisement and
the session loop.

| Crate | Owns |
|---|---|
| `openplay-app` | Program `openplay`. The PC app: Share, Receive and Remote view in one window, the status icon (`tray*.rs`), the command line `list`, `cast` and `view` (`cli.rs`), and the switch and the question for `openplay-local-send` |
| `openplay-sender` | Program and library. egui UI, receiver list, `casting/` for all three protocols (one file each; `openplay/` split by concern), `control.rs` (stop, time limit, code, live numbers) |
| `openplay-receiver` | Program and library. egui window (waiting, prompt, code, video) plus `net/` — signalling server, advertisement, the Allow gate, session loop and the abilities. Starts UxPlay (`uxplay.rs`) and OpenPlay's own AirPlay receiver (`airplay_rx.rs`), each behind its own switch |
| `openplay-ui` | Theme and widgets of the windows, shortcuts, the settings, help and About pages (one About text for all three programs, `src/about.rs`), opening animation and app icon. egui and `openplay-common` |
| `openplay-airplay` | AirPlay: HAP pairing, SRP, NTP, mirror stream, TLV8. Also `fairplay.rs`, which has no callers |
| `openplay-airplay-rx` | OpenPlay's own AirPlay *receiver* (iPhones and Macs cast to OpenPlay): a Rust port of UxPlay 1.73.7, FairPlay included (maintainer decision of 22 Dec 2026 in `docs/crypto.md`). Wired into the receiver behind its own switch, off at every start; one real Apple device has mirrored through it on Android (`docs/evidence/android-airplay/`), never on the desktop receiver. See `docs/airplay-rust-receiver.md` |
| `openplay-airplay-rx-jni` | JNI facade of `openplay-airplay-rx` for the Android app |
| `openplay-vnc` | View-only VNC client core, used by the PC app's Remote view window; never tried against a real VNC server |
| `openplay-ipp` | "Print Inbox": a driverless IPP printer on the local network that hands each printed job to its caller as a question; only the caller's accept saves the file, and no timer accepts. No program calls it yet; tested in one process only, never tried with a real phone. See its [README](../crates/protocols/openplay-ipp/README.md) |
| `openplay-captions` | On-device live captions core; receiver feature `captions`, off by default |
| `uxplay-ref` | In `tools/`, test-only: UxPlay's C compiled so the Rust port can be compared with it byte for byte. Never linked into a program |
| `openplay-miracast` | Miracast/WFD: RTSP, WFD params, Wi-Fi Direct (Linux) |
| `openplay-dlna` | Play a file on a UPnP/DLNA TV: SSDP search, device description, AVTransport SOAP, and a one-file HTTP server with Range support. Used by the sender's `app/media.rs`. Not tried on a real TV |
| `openplay-airdrop` | Receiving files from Apple devices over AirDrop, above the radio link, "Everyone" mode only: mDNS on one named interface, HTTPS, bounded readers, a one-question consent gate. A library and a hand-run example; used by no program. Tested in one process only, never tried with an Apple device. See its [README](../crates/protocols/openplay-airdrop/README.md) |
| `openplay-pipeline` | GStreamer pipeline construction, encoder probing, and `webrtc.rs` — SDP and trickle ICE over `webrtcbin` |
| `openplay-signaling` | TLS WebSocket signalling client and server |
| `openplay-reach` | Reach (EXPERIMENTAL): pairing with a receiver on another network through a relay. Reach ID, relay messages, `ReachClient` |
| `openplay-local-send` | Quick Send for helper programs on the same computer: the endpoint on 127.0.0.1, its rules, and the client. Used by `openplay-app`; never tried with a real helper program. See [local-send.md](local-send.md) |
| `openplay-nekodrop-plugin` | In `tools/`: a plugin for the Windows app NekoDrop. A bridge between NekoDrop's plugin lines and the client of `openplay-local-send`; never run under NekoDrop. See its [README](../tools/openplay-nekodrop-plugin/README.md) |
| `openplay-relay` | In `tools/`: the self-hosted Reach relay. Pairs by ID and copies bytes it cannot read. See `docs/relay-design.md` |
| `openplay-discovery` | mDNS advertisement and browsing |
| `openplay-protocol` | `SignalingMessage` wire format and connection state machines. The messages are used; **the state machines still have no callers** |
| `openplay-crypto` | Certificate lifecycle, `tls.rs` (server, pinned and unpinned client configs) and `pairing.rs` (SPAKE2 code, remembered devices) |
| `openplay-crypto-jni` | `pairing.rs` compiled in with `#[path]`, a handle-based facade and JNI functions for the Android app (#184). Host-tested, called from a desktop JVM, and used in the Android app on emulators and one tablet; never on a phone |
| `openplay-capture` | Screen capture abstraction: the portal on Linux, the display size elsewhere, and the extra display of a Mac |
| `openplay-common` | `AppConfig`, XDG paths, logging, shared constants |
| `openplay-abilities` | Abilities, grants and the ability consent prompt; Quick Send, Shared Clipboard, Pick Up, touch control, Camera Link and Notice Sync; OS service traits with fakes. Used by the sender and the receiver |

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

**Sound with a screen cast is OpenPlay only** (AirPlay has audio-only Sound
Only, see [protocols.md](protocols.md#audio-sound-only-raop)). The sender can add an Opus track, taken with
`pulsesrc` from the monitor of the default output on Linux and with `wasapi2src`
(else `wasapisrc`) in loopback on Windows, to `SenderPipeline` (`attach_audio`).
`ReceiverPipeline` plays it with `autoaudiosink`. It is off by default, was never
run on Windows by a person, and is not offered on macOS (`system_audio_supported()`). The AirPlay and Miracast screen pipelines
are video only. `openplay-miracast` has a `WfdAudioCodecs` type, but M4 sends no audio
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
`avfvideosrc` on macOS, selected in `pipeline/encoder.rs`. Casts from a Mac have
been made by hand; no test covers either system's capture, and none from Windows is
on record. See the README Status section.

For a "Second Screen" from a Mac (EXPERIMENTAL), `CaptureSession` also holds an
extra display made by `virtual_display.rs` with Apple's private
`CGVirtualDisplay` classes. Its pictures do not come from `avfvideosrc`: in a
program with a window, AVFoundation cannot set up its capture for a display
added after the program started (`com.apple.cmio` logs "SetupScreenCapture
returned false"), and the element then waits for ever without an error. They
are taken with `CGDisplayStream` in `display_stream.rs` and pushed into an
`appsrc` by `pipeline/display_source.rs`, chosen by `CaptureConfig::display_id`;
as on Wayland, pictures come only when the screen changes, so `steady.rs`
repeats the last one. The display is removed when the session is dropped.
Cast from one Mac to one Android tablet on 31 December 2026 (README Status).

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
`MSRV` job. Both check `--workspace` minus `openplay-pipeline`, `-sender`,
`-receiver` and `-app`, so they cover every crate that builds without GStreamer
or PipeWire, and a new crate is picked up
automatically. The macOS job installs GStreamer and runs `cargo check` on
the other four as well. On Windows the `Windows build and test` job installs
GStreamer, builds every crate and runs all the tests.

These crates cannot be usefully cross-checked from Linux with
`cargo check --target`: `ring` and `aws-lc-sys` compile C that a Linux `cc` will
not build for those hosts, so such a run fails for reasons unrelated to the
code. Native runners are the only reliable signal.

### Configuration is validated again after overrides

`AppConfig::load_or_create_at()` writes defaults on first run, then validates.
Every program calls it and then calls `validate()` **again** after applying CLI
overrides, because `--port 0` and `--name ""` bypass the first check. See
[configuration.md](configuration.md).

## The OpenPlay/WebRTC path

This is the native protocol, used by both programs. Casts between two machines were
made by hand in December 2026, but no run is kept with the logs of both ends, and the
automated tests all run in one process. Read this as "here is the call path".

### Receiver: `receiver/src/net/`

`net::start` runs before the window opens, and returns a `NetHandle` which the
window holds till the process ends. In order:

1. `CertificateManager::load_or_generate(data_dir)`.
2. `SignalingServer::bind` on `[::]:port`, falling back to `0.0.0.0`. Binding comes
   before advertising, so that a second receiver on a busy port shows an error and is
   never listed.
3. `ReceiverAdvertiser::new(...)`, inside `runtime.enter()` because the mDNS daemon
   needs a reactor. The fingerprint in the TXT record is that of the certificate the
   server presents.
4. The server task, and a `SessionLoop` task, which owns all session state and
   handles one message at a time.

A failed advertisement is not fatal. The window says so, and the sender can add
the receiver by IP address. A failed bind is fatal.

### Sender: `sender/src/casting/openplay/`

`start_openplay_cast` is called from the `Protocol::OpenPlay` arm of
`sender/src/app/casts.rs`.

- A **discovered** receiver must publish a fingerprint, and the connection is
  pinned to it (`client_config_pinned`). There is no fallback.
- A receiver **added by address** has none. `client_config_unpinned` accepts the
  certificate and records its fingerprint; the code exchange then proves it.

It starts the capture (none for Sound Only or a files-only session), connects to
each address in turn (five seconds each),
sends `SessionRequest` and goes through approval. It builds `SenderPipeline` only
after `SessionAccept`. `drive_session` then passes SDP and ICE both ways, sends a
`Ping` every second, and updates the live numbers. If an approved session is
lost, the sender reconnects (waiting up to 10 seconds between tries) till Stop is
pressed. Allow is needed again each time. A cast through a relay and a files-only
session are never reconnected.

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

Up to `max_screens` approved senders (4 by default, 5 at most) are shown together.
A prompt or a code is exclusive: while one is on screen, another sender is refused
as `Busy`. An address that was just refused has to wait, and `Busy` then carries
`wait_secs`. Only the connection which owns a session may end it.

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

### Ability data channels: input, camera, notices

Touch control (#199), Camera Link (#191) and Notice Sync (#198) each run on
their own data channel, labelled with the ability's wire name (`input`,
`camera`, `notices`), opened by the device that asked, only after the grant,
exactly like `clipboard` and `files`. The messages are binary, one per data
channel message, big-endian with exact lengths, so Rust and Kotlin agree byte
for byte with no JSON parser in between:

- `input` (`openplay-abilities/src/input/wire.rs`): key and button (`u16`
  code, pressed flag), motion and scroll (`i16` in 1/64 pixel, so no NaN can
  be sent; scroll is in pixels with the sign of the fingers' motion),
  heartbeat every 2 s (the host ends a session after 10 s of silence; a
  heartbeat never keeps a key down), and release-all. At most 5 bytes.
- `camera` (`camera_link/wire.rs`): start with the stream parameters, started,
  stop with a reason, and each H.264 access unit as a length then data
  messages. The Allow is the ordinary `ability` request; the parameters come
  in start, after the grant, so `CameraLink::ask` takes none and `start`
  takes them with the sending device, which must be the one allowed. A data channel and not a video track, because the cast's offer
  is negotiated once before any Allow and the pipeline has no renegotiation,
  and because the computer's rules judge encoded access units.
- `notices` (`notice_sync/wire.rs`): post (time and five length-prefixed
  strings) and withdraw, at most 4096 bytes. The computer cleans every post
  again. Each device keeps its own app allow list, both empty by default, and
  no message reads or changes the other's. The phone sends a private notice
  only as its public version, or not at all.

Anything malformed closes the channel, including a camera frame before
start. Rates are bounded per channel, not by one common rule: the `input`
reader allows 8 heartbeats or release-alls a second (events are paced by
`InputHost`), the `notices` reader 128 messages a second, and on `camera` the
session's watchdog judges frame rate and size (`CameraLink::on_frame`), not
the reader. The phone bounds what waits for a busy channel: at most 16 input
messages, none older than 500 ms, else all of it becomes one release-all;
at most 64 notice messages, a newer post replacing a waiting one and a
withdraw taking back a waiting post. `fixtures/{input,camera,notices}/wire.json`
pin the bytes on both sides.

**`PROTOCOL_VERSION` stays 3.** No `SignalingMessage` changed: an ability is
asked for with the v3 `ability` message, whose `kind` was already free text.
A v3 build that lacks one of these abilities answers the request `deny` /
`unsupported` (`AbilityMessage::unsupported_reply`), and its accept rule
closes any channel whose label it does not know, so an old and a new build
never exchange these messages; the new build just sees the ability refused.

**These formats are frozen; a change is a new ability.** An older reader
closes the channel on a kind it does not know, so a kind is never added to
`input`, `camera` or `notices`. An incompatible change gets a new ability
name and channel label (for example `input2`); an old build answers that
request `deny` / `unsupported`, and the new build falls back to the old name
or tells the person. Tests on both sides check that each reader knows exactly
the listed kinds (`the_kinds_are_exactly_the_frozen_set` and its Kotlin twins).

### What covers it, and what does not

- `crates/net/openplay-signaling/tests/loopback.rs` — over real loopback TLS: a full
  exchange, a wrong pin, invalid messages, and the keepalive and idle timers.
- `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` — two `webrtcbin`s in one
  process, video alone and video with sound. It uses a test-source **look-alike**
  of `SenderPipeline`, because the real one needs a desktop portal and a click.
- `crates/core/openplay-crypto/tests/tls_handshake_test.rs` — pinning.
- Unit tests in `crypto/src/pairing.rs`, `receiver/src/net/` and
  `sender/src/casting/openplay/handshake.rs` — the code, remembered devices and refusals.

Not covered by any automated test: two machines, a real network, mDNS between hosts,
and the real capture-fed sender pipeline. `SenderStateMachine` and `ReceiverStateMachine` are
still not used by either program. For the message list see
[protocols.md](protocols.md#openplay-webrtc).
