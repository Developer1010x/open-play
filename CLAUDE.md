# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

**Before you act, use the project's workflow.** [`AGENTS.md`](AGENTS.md) holds the workflow and grounding rules for every session (human or AI); this `CLAUDE.md` is what good code is, and on any conflict this file wins. The repo ships a specialist agent set in [`.claude/agents/`](.claude/agents/README.md) and skills in [`.claude/skills/`](.claude/skills/README.md): reach for them rather than improvising — `/op-plan` before a non-trivial change, `/op-build` to build one in an isolated worktree, `/op-review` before a PR, `/op-fix` for a bug. Running several agents at once: one writer per file scope, each in its own git worktree with its own `CARGO_TARGET_DIR`, and verify every returned branch before trusting it. `scripts/check-agents` enforces the agent guardrails.

**Every folder has a `README.md` and every Rust file starts with a `//!` header.** `scripts/check-docs` fails CI when one is missing, so a new folder or `.rs` file gets its README line or header in the same change. The folders that must not have a README (`third_party/`, Android `res/`, `assets/` and `jniLibs/`, `.github/` itself and `.github/ISSUE_TEMPLATE/`) and the two generated Rust files with no header are listed in that script with the reason.

Longer-form documentation lives in `docs/`. Start with `docs/README.md`. See also `docs/standards.md` and `docs/roadmap.md`.
`docs/architecture.md` and `docs/contributing.md` cover most of what follows in
more detail; this file is the quick reference.

## Commands

```bash
# Build everything
cargo build

# Build release binaries
cargo build --release

# Run the PC app (share and receive)
cargo run -p openplay-app

# PC app command line (crates/apps/openplay-app/src/cli.rs); list and cast open no window
cargo run -p openplay-app -- list            # or: -- cast --to "Living Room" [--protocol airplay] [--minutes 30] [--max-height 720] [--second-screen]
cargo run -p openplay-app -- view            # Remote view: another computer's screen over VNC, view only

# Run the sender
cargo run -p openplay-sender

# Run the receiver
cargo run -p openplay-receiver

# Run all tests
cargo test

# Run tests for a specific crate
cargo test -p openplay-protocol
cargo test -p openplay-airplay

# Run a single test by name
cargo test -p openplay-protocol test_serialize_session_request

# Lint
cargo clippy --all-targets --all-features -- -D warnings

# Format
cargo fmt --all

# Check without producing binaries
cargo check --all-targets

# Run CI's main steps, in CI's order (or fmt, clippy and tests for one crate plus its dependents)
scripts/check            # scripts/check openplay-protocol

# Two of the repo checks CI's lint job also runs (each has a --self-test)
sh scripts/check-agents  # agent and skill definitions
sh scripts/check-docs    # a README.md in every folder, a //! header on every Rust file

# Audit dependencies: advisories, licences, bans, sources (deny.toml)
cargo deny check

# Build the vendored UxPlay (AirPlay receiving; needs cmake, libplist, openssl)
scripts/build-uxplay

# Probe a real AirPlay receiver (hardware check, see docs/crypto.md)
cargo run -p openplay-airplay --example pair_probe -- 192.168.1.11:7000
```

GStreamer must be installed before building. On Linux, PipeWire and XDG Desktop Portal are also required. See `docs/install.md` for platform-specific install commands.

**The `nice` GStreamer plugin is a hard requirement for anything WebRTC**, and it ships separately from `gst-plugins-bad` everywhere (`gstreamer1.0-nice` on Debian/Ubuntu, `libnice-gstreamer1` on Fedora, part of `libnice` on Arch). Without it `webrtcbin` constructs successfully and then refuses every `sink_%u` pad request, so a cast fails with no useful error. `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` asserts the plugin is present up front rather than failing obscurely, which means `cargo test --all` fails on a machine that lacks it. Check with `gst-inspect-1.0 nice`.

CI (`.github/workflows/ci.yml`) runs `fmt --check`, then `clippy -D warnings`, then `scripts/check-agents`, `scripts/check-docs` and the QA sheet checks in the lint job; `cargo test --all` on Ubuntu; a `Windows build and test` job (clippy and every test on Windows); a `cross-platform-check` on macOS and Windows; an `MSRV` job pinned to 1.88.0; `cargo deny check`; and, after lint and tests pass, a release build and the `.deb`. Formatting gates linting — a fmt failure hides every clippy finding behind it. A separate workflow (`pr-body.yml`) fails a pull request whose body lacks a heading of `.github/PULL_REQUEST_TEMPLATE.md`.

**Branches: there is one long-lived branch, `master`.** A pull request goes straight into `master`, and releases are cut from `master` only. CI runs for a pull request into `master` and for a push to `master`.

## Project status

Do not assume a feature works because a type for it exists. Equally, do not assume it is unwired because this file once said so. As of this writing:

- **OpenPlay (WebRTC) is wired to both binaries.** `crates/apps/openplay-receiver/src/net/` starts `ReceiverAdvertiser` and a TLS `SignalingServer`, gates every session behind Allow and then a proof, builds a `ReceiverPipeline` and answers the SDP offer. `start_openplay_cast` in `crates/apps/openplay-sender/src/casting/openplay/` is called from the `Protocol::OpenPlay` arm of `app/casts.rs`. `crates/media/openplay-pipeline/src/webrtc.rs` drives offer/answer and trickle ICE. **No cast between two machines is fully recorded.** Hand runs in December 2026 connected and showed a picture (Linux to Windows on 26 December, from the sender's log only: `docs/qa/v0.3.0-beta-go-no-go.md`; a Linux laptop and a Mac to an Android tablet on 25 December: #188; on 31 December, on one network with Allow and the code, a Mac to a Linux laptop and a Mac to an Android tablet), none with logs from both ends. Do not call it working between two machines. Between two networks there is one try, on 31 December 2026: a Mac on a phone hotspot cast to a Linux laptop at home over Tailscale, it connected and showed a picture, and it dropped after about 55 seconds. A long cast between two networks has not been seen. The automated coverage is in-process: `crates/net/openplay-signaling/tests/loopback.rs` and `crates/media/openplay-pipeline/tests/webrtc_loopback.rs` (video, and video with audio, using test sources in place of `SenderPipeline`).
- **Access to the receiver is Allow, then a 6-digit code.** `crates/core/openplay-crypto/src/pairing.rs`: SPAKE2 with the code as password, bound to the TLS certificate fingerprint, one guess per Allow. Remembered devices skip the code, **never the Allow button**; secrets are in `paired-senders.json` / `paired-receivers.json` (0600) in the data dir, and the receiver has "Forget remembered devices". The sender refuses a `SessionAccept` without the receiver's proof. Do not weaken any of this, and do not add a timeout that accepts. A prompt or code is exclusive: a second sender gets `Busy`. Up to `max_screens` (default 4, limit 5) approved senders are shown together; ending one must never clear another sender's prompt or code. The name on the prompt is the sender's configured `display_name`, sanitised, and chosen by the sender, so treat it as a security-relevant value. `PROTOCOL_VERSION` is 3 (3 added ability messages and data channels, #93); raise it when the wire format changes incompatibly.
- **Receivers added by IP** (all three protocols) are supported. A manual OpenPlay receiver connects with `client_config_unpinned`, and the code is what authenticates it. Discovered receivers stay pinned with no fallback; `ManualOpenPlay` is a separate variant so that nothing from the network can switch pinning off.
- **No time limit on casts by default.** The old 120 s disconnect is fixed by 30 s WebSocket pings from both ends. The sender has an optional "Stop after N min" for all protocols, and reconnects a lost OpenPlay session (Allow is asked again). Status text for a live cast must not contain "ended", "failed", "stopped" or "error".
- **Sound with a screen cast is OpenPlay only**: optional "Share computer sound", off by default, Opus, captured on Linux (`pulsesrc` on `@DEFAULT_MONITOR@`) and, by code never run on a Windows computer, on Windows (`wasapi2src`, else `wasapisrc`, with `loopback`); on macOS the option is greyed out (`system_audio_supported()` in `openplay-pipeline`). AirPlay and Miracast screen casts carry no sound.
- **"Sound Only"** (the computer's sound without the screen, Linux sender) is built for OpenPlay receivers (`sound_only` in `casting/openplay/session.rs`) and for AirPlay speakers and TVs over classic RAOP (`casting/airplay_audio.rs`, `openplay-airplay/src/raop/`). OpenPlay: tested in one process, never between two machines. AirPlay: never tested on real AirPlay hardware.
- **Reach through a relay (EXPERIMENTAL, off by default)** is built in both desktop apps and in the Android app, and tested in one computer only (the Android side against the real relay and Rust code, and on an emulator with no picture sent), never between two networks and never on a phone. `CastRoute::Reach` is unpinned and comes only from an ID the user typed; Allow and the code are asked every time, nothing is remembered, and there is no reconnect because an ID works once. The relay carries signaling, never video. See `docs/relay-design.md`.
- **"Second Screen"** (extending the desktop) is partly built: virtual-monitor capture and a sender option exist on Linux (GNOME, OpenPlay receivers only). One hand run is on record: from an Ubuntu GNOME laptop to one Android tablet on 25 December 2026 (#189, no photo, delay not measured); it has never been cast to a desktop receiver. A macOS sender has it too, EXPERIMENTAL: `crates/media/openplay-capture/src/virtual_display.rs` makes the extra display with Apple's private `CGVirtualDisplay` classes, looked up at run time (missing class or selector: "This Mac cannot make an extra screen.", never a crash), and its pictures are taken with `CGDisplayStream` (`display_stream.rs`, fed to an `appsrc` by `openplay-pipeline/src/display_source.rs`), never with `avfvideosrc`: in a program with a window that element gets no picture of a display added after the program started, and says nothing (the first cast from the sender window stood still at "negotiating" for that reason); the display lives as long as the `CaptureSession`. On 31 December 2026 one Mac (macOS 26.7.3) cast its extra display to one Android tablet (Lenovo TB-X304L), from the command line (`openplay cast --second-screen`) and from a test program with a window: the tablet's log counted 1280x720 pictures at 16 to 31 a second, and a screenshot of the tablet showed the extra desktop with a Finder window that had been moved onto it. The sender window itself was not used for it by a person after the fix, the delay was not measured and no log or photo is kept, so do not call it working. Windows has none. Use exactly the names "Sound Only" and "Second Screen".
- **Abilities during an OpenPlay cast** (`openplay-abilities`) are called by both apps. The sender and the receiver use "Quick Send" (files) and "Shared Clipboard" (`casting/openplay/files.rs`, `clipboard.rs`; `net/files.rs`, `net/clipboard.rs`): tested in one process; during a cast no file has been sent between two running apps, and the clipboard has run only in tests. Quick Send also works with no cast running, on the desktop apps: `SessionRequest.files_only` asks for a session with data channels only, behind the same Allow and code; the receiver ends it if its offer has a picture or sound (`handle_offer`), an older receiver refuses it before any prompt because it names no codec, and the Android app reads the field and refuses it the same way whatever it names. Tested in one process (`data_only_loopback.rs`, the sender's session tests) and by hand: on 30 December 2026 files went Mac to Mac, Mac to a Linux laptop and back, with equal SHA-256 (`docs/evidence/quick-send-files-only/`), and on 31 December Mac to Linux and Linux to Linux, with equal checksums; never on Windows. The receiver also handles touch control, "Camera Link" and "Notice Sync" from a phone (`net/input.rs`, `net/camera.rs`, `net/notices.rs`). Touch control plays its events through the XDG RemoteDesktop portal on Linux, `CGEventPost` on macOS (only once the user has given OpenPlay the Accessibility permission; on one Mac on 29 December 2026 a tablet's swipes moved the pointer, and a tap, a key, a drag and a scroll were not tried) and `SendInput` on Windows (never run on Windows by a person); clicks and scrolls are kept on the main screen on both. "Notice Sync" shows its notices through D-Bus on Linux, `osascript` on macOS (a shown notice cannot be taken down there) and a toast on Windows (never run on Windows by a person). "Pick Up" (one web link either way during a cast; `casting/openplay/link.rs`, `net/link.rs`) shows each arriving link with its host and opens it only after a person presses Open: tested in one process, never between two running apps, and no link has been opened by a real browser on any system. An ability request raises a prompt and nothing is granted until a person answers; no timeout accepts. Do not weaken it.
- **Quick Send from other programs on the same computer** (`openplay-local-send`, PC app only, off by default): a program that proves it has the token, on 127.0.0.1 port 7295, may ask to send files to a discovered OpenPlay receiver. It sends bytes, never a path, and every send is a question in the OpenPlay window that only a click on Send answers; what follows is the ordinary Quick Send, with Allow and the code. Tested in one process only, never with a real helper program and never on Windows. Do not add an answer by key, timer or tray, an "always", or a path in a message. See `docs/local-send.md`.
- **Receiving files from Apple devices over AirDrop** (`openplay-airdrop`) is a library and one hand-run example (`airdrop_probe`); **no app calls it.** Built and tested in one process only, against a small sender written for the tests; never tried with an Apple device, never built or run on Windows or Linux by a person. Do not call it working. It is the part above the radio link, in the open "Everyone" mode only, and an iPhone looks for receivers over Apple's AWDL link, which OpenPlay does not provide off macOS. Nothing is saved without a person's Accept of the one open `Question`; no timer accepts (the 2-minute limit only refuses). Do not weaken it. The body of `/Ask` is read before any consent by the crate's own bounded reader (`src/bplist.rs`), and every size, count and time limit is in `src/limits.rs`. See the crate's README.
- **"Remote view"** (another computer's screen over VNC, view only, no key or mouse is sent) is a page of `openplay-app` and the `openplay view` command, on `openplay-vnc`. Tested against a scripted in-process server only, never against a real VNC server.
- **"Print Inbox"** (`openplay-ipp`: the computer appears as a printer on the local network, and a page printed to it from a phone's Print menu is saved as a file after a person accepts) is a library that **no app calls**; only its probe example `ipp_probe` starts a printer. Built and tested in one process only (`tests/loopback.rs`; the probe with `--loopback` against the `ipptool` of macOS on one Mac, 30 December 2026). **Never tried with a real phone**, iPhone or Android, and it is not known whether an iPhone lists the printer at all. Built and tested on macOS only: a security-audit fix closes a file before it is deleted or given its name, because Windows may refuse either on an open file (`save` and `spool_document` in `server.rs`), and that fix has never run on Windows. Nothing is saved without the caller's `accept`, and no timer accepts; the name on the question is chosen by the sending device and reaches the caller only through `Question::name_line()`. The connection is plain HTTP, not encrypted. Do not weaken any of this. Use exactly the name "Print Inbox".
- **Live captions** (`openplay-captions`, on-device Whisper) are behind the receiver and app feature `captions-whisper`, off by default and in no release build (`docs/live-captions-design.md`).
- **The Android app** (`android/`, Kotlin; flavours `phone` and `board`) receives OpenPlay casts (pairing through `openplay-crypto-jni`, media through libwebrtc) and AirPlay mirroring (through `openplay-airplay-rx-jni`), and the phone build shares its screen. Tried on an emulator, and by hand on one tablet (Lenovo TB-X304L, Android 8.1) on 25 December 2026: casts to it from a Linux laptop and a Mac, the tablet sharing its screen, and AirPlay mirroring from one Apple device (#188, #190, `docs/evidence/android-airplay/`). The hand runs kept no full log or photo, so do not call them verified. Never tried on a phone; not released. Status: `android/README.md`; the detail for developers (modules, limits, gate rules, tests) is in `docs/android-development.md`. A change to a wire message or to `fixtures/` must be mirrored there (the `android-parity` agent reports what).
- **Every app has an "About OpenPlay" page**: under More in the PC app, the sender and the receive-only app (there beside Settings), and the last button on the Android main screen. The text is in `crates/ui/openplay-ui/src/about.rs` (one text for the three desktop apps, with tests that hold its figures to the packaging files and the code) and `android/app/src/main/kotlin/org/openplay/app/about/AboutText.kt`. It says how far each thing was tried, so a change to a feature's status is made there too. It calls nothing on the network.
- **Receiver launcher and presenter drawing:** a menu launcher for `openplay-receiver` exists in `data/` (#61/#64, merged). The receiver has presenter control and drawing over the video (#69), unit-tested only, never tried on a real touch board.
- **Miracast sending is wired end to end but has never been verified against a real sink.** Do not call it working. The session now holds the RTSP control connection open for the life of the cast (`rtsp_server::serve_control_channel`, keepalive pings, `Ended` only on shutdown or when the sink leaves) — an earlier version sent `Ended` on the line after `Ready` and dropped the socket right after M7, which ended every cast in milliseconds. Note the shape of that bug when touching this code: **returning from `run_session` by any route ends the cast**, because dropping `conn` sends the sink a FIN and dropping `evt_tx` reads as `None` in the caller's select.
- **AirPlay sending** is partly working. HAP pairing used a fabricated SRP group and could never succeed; that is fixed and now uses the real RFC 5054 3072-bit group. Transient pairing was reported working in #27 (2026-08-26, a Mac running AirTunes/950.7.1, wire-tested; no log or capture is kept in the repo and it has not been independently reproduced); mirroring to a receiver that needs authentication is not built yet, because video cannot be sent over the encrypted channel (#66). FairPlay **will not be implemented** — `fp_setup` has no callers and must not acquire any. Apple TV 2nd/3rd generation are turned away by the advertised transient-pairing feature bit, **not** by model string: the string is self-reported and third-party receivers reuse it. See the decision in `docs/crypto.md`.
- **Receiving from iPhones and Macs uses vendored UxPlay** (`third_party/uxplay/`, v1.73.7, GPL-3.0, files unmodified, built from a copy with `patches/uxplay/` applied; credits in `third_party/README.md`), built separately with `scripts/build-uxplay` (CMake, not Cargo). It contains UxPlay's FairPlay code (`lib/playfair`) by a dated maintainer decision in `docs/crypto.md`. Never edit `third_party/` in place. OpenPlay's own AirPlay *sender* still has no FairPlay. **UxPlay is being replaced by OpenPlay's own receiver in Rust** (decision of 22 December 2026 in `docs/crypto.md`): a port of UxPlay, FairPlay included, where every FairPlay value must match UxPlay's C byte for byte in a test. The receiver can start it (Linux only, off by default, UxPlay's own window and a 4-digit PIN that OpenPlay picks for each run, **not** the Allow gate: `docs/uxplay-wiring.md`); tried with one iPhone on 16 and 22 December 2026: it paired and mirrored, a little laggy; the build with the later patches has not been used with an Apple device since. OpenPlay's own Rust receiver is wired into the receiver too, behind its own switch, off at every start and behind the Allow prompt and a 4-digit code (`src/airplay_rx.rs`); on the desktop it has never been tried with an Apple device (on Android one Apple device has mirrored through it, see the crate table).
- **Screen capture is only exercised on Linux.** On macOS and Windows capture is left to GStreamer's own elements and has no recorded test (one hand cast from a Mac on 25 December 2026, see "Capture abstraction" below). `query_primary_display_size()` in `openplay-capture/src/desktop.rs` uses `GetSystemMetrics` on Windows and CoreGraphics on macOS, with 1920x1080 as fallback. Linux capture offers a screen or a single window through the portal. The Windows build was broken outright until #25 made `openplay-capture` declare the `windows` crate it uses.
- **`CertificateManager` and the `tls.rs` builders now have callers.** The receiver calls `CertificateManager::load_or_generate` and serves `server_config()`; the sender pins with `client_config_pinned`. A certificate *is* generated on the receiver's first launch, in the data directory.
- **Twenty-seven crates** (including the test-only `uxplay-ref` in `tools/`). `openplay-ui` is the common theme of the windows. `openplay-app` (binary `openplay`) is the PC app: it uses the sender and receiver as libraries and `openplay-vnc` for Remote view, and receiving is off till the user starts it. Smart boards use `openplay-receiver` only. The sender can cast to up to 5 receivers (one AirPlay and one Miracast at most, they use fixed ports). Both binaries also use `-common`, `-crypto` and `-ui`. Manifests are still expected to describe what is actually used — if you drop a call path, drop the declaration.

## Architecture

OpenPlay is a Rust workspace. The application binaries are `openplay` (the PC app, crate `openplay-app`), `openplay-sender` and `openplay-receiver`; `tools/openplay-relay` is a fourth binary, for a server, and `tools/openplay-nekodrop-plugin` a fifth, which the Windows app NekoDrop runs. The other crates are libraries, and the two `-jni` crates are built as shared libraries for the Android app.

### Protocol flow — OpenPlay (WebRTC)

Implemented in `receiver/src/net/` and `sender/src/casting/openplay/`. No cast between two machines is fully recorded (see Project status).

1. **openplay-receiver** (`net::start`) generates or loads its certificate, binds `SignalingServer` on `[::]:port` (falling back to `0.0.0.0` if the dual-stack bind fails) with the matching `ServerConfig`, and only then registers `ReceiverAdvertiser` over mDNS with the SHA-256 fingerprint in the `fp` TXT key, so a receiver that cannot have the port never shows itself. Advertisement failing is degraded, not fatal — the server still accepts a sender given the address by hand.
2. **openplay-sender** runs `ReceiverBrowser`. A discovered receiver needs **both** an address and a fingerprint, never falling back to unpinned TLS; only one added by IP connects unpinned. It tries each advertised address with `SignalingClient` over `wss://`.
3. `SessionRequest` (with `paired`) → the receiver checks protocol version, H.264 support and whether it is busy, raises `Status::PendingConsent` and **waits for a human**. After Allow it sends `PairingChallenge` (new device, code on screen) or `AuthChallenge` (remembered). `SessionAccept` is sent only after the sender's proof. The sender waits without a timeout, checking Stop and the typed code every 200 ms.
4. The sender builds `SenderPipeline` (only after acceptance — no point touching the GPU sooner) and plays it, which makes `webrtcbin` raise `on-negotiation-needed`. `WebRtcPeer` (`pipeline/webrtc.rs`, `Role::Offerer`) produces the offer; SDP and trickle ICE cross in both directions over signaling.
5. The receiver builds `ReceiverPipeline` on the offer, starts it **before** answering (an unstarted `webrtcbin` has no clock and gathers no candidates), answers as `Role::Answerer`, and paints decoded RGBA frames in the egui window.
6. Teardown: `SessionEnd` from the owning connection, `WebRtcEvent::Disconnected`, or a 2-second liveness tick that notices the reply channel closed. `SessionEnd` from a non-owning connection is ignored, so a stranger cannot stop someone's cast.

AirPlay and Miracast have no part in this approval flow.

### Protocol flow — AirPlay

1. Sender discovers AirPlay receivers via `AirPlayBrowser` (discovery).
2. User selects a receiver; `start_airplay_cast` in `casting/airplay.rs` is called.
3. `AirPlaySession` (airplay/session.rs) spawns `run_session`, which starts an NTP server on port 7010, then tries `http_session::negotiate` (`GET /info` → `POST /stream`). On a `401`/`403`/`404`/`470`/`501` **status line** it falls back to `negotiate_with_auth`: HAP **transient** pair-setup (airplay/hap_pairing.rs, SRP-6a math in airplay/srp.rs), then `POST /stream` over the encrypted control channel. The fallback matches the typed `AirPlayError::HttpStatus { code }`, taken from the status line only — it must never be parsed back out of an error's text, where `Content-Length: 1401` once read as a `401`. **There is no FairPlay phase** — `fairplay.rs` has no callers, and a receiver that does not advertise transient-pairing support is refused before pairing is attempted.
4. `AirPlaySenderPipeline` (pipeline) captures screen → encodes H.264 → emits NAL units to an appsink.
5. The casting loop reads NAL units, copies the SPS/PPS out of the first frame and sends them once as codec data (`send_codec_data`), then forwards every access unit unmodified via `AirPlaySession::send_video_frame` (airplay/mirror_stream.rs).

### Protocol flow — Miracast

1. Sender discovers Miracast receivers via `MiracastBrowser`. On Linux, Wi-Fi Direct peers are found via `wifi_direct.rs` through wpa_supplicant D-Bus.
2. `MiracastSession` (miracast/session.rs) performs Wi-Fi Display negotiation over RTSP M1–M7 (miracast/rtsp_server.rs, miracast/wfd_params.rs). After a P2P group forms, **the source is the RTSP server** — OpenPlay listens on 7236 for the sink.
3. Once negotiated, `MiracastSenderPipeline` captures screen → H.264 → RTP → UDP to the sink.

### Key design patterns

**Session events via channels**: `AirPlaySession` and `MiracastSession` report status back to the casting loop through a `tokio::sync::mpsc` channel of `SessionEvent` enums (`Ready`, `Ended`). The casting code awaits `Ready` before starting the pipeline, because the negotiated resolution and port are not known until the handshake completes.

**GStreamer talks back over an unbounded channel**: `WebRtcPeer` in pipeline/webrtc.rs turns `webrtcbin`'s GObject signals into `WebRtcEvent`s on a `tokio::sync::mpsc::UnboundedSender`. Unbounded is not laziness — these fire on GStreamer streaming threads, and `Sender::blocking_send` panics outright when called from inside a runtime thread, while `UnboundedSender::send` is synchronous and needs no reactor. Traffic is a handful of messages per session.

**Exactly one peer offers**: `Role::Offerer` answers `on-negotiation-needed` by building an offer; `Role::Answerer` ignores that signal and produces an answer only once `set_remote_description` has fed it an offer. Both offering, or neither, gives a session that negotiates forever and carries no video.

**No STUN or TURN is configured**, so only host candidates are gathered. That is deliberate — casts are LAN-local and contacting a third-party STUN server would leak that a cast is happening. The one exception is a Reach cast through a relay, and only with a STUN server the user typed (`WebRtcPeer::set_stun_server`).

**Encoder probing**: `probe_best_encoder()` in pipeline/encoder.rs queries the GStreamer registry at runtime *and* tries to instantiate each candidate, since a factory can be registered while the hardware is absent. Priority is VA-API → NVENC on Linux, VideoToolbox on macOS, Media Foundation → NVENC on Windows, x264 as universal fallback. **Never hardcode an encoder type.** The one bypass is the `force_sw_encode` config flag, handled by `select_encoder()` in sender/src/casting/capture.rs.

**Config validation runs twice**: `AppConfig::load_or_create_at()` writes defaults on first run and validates. Both binaries then call `validate()` **again** after applying CLI overrides, because `--port 0` and `--name ""` bypass the first check.

**Capture abstraction**: `CaptureSession` wraps platform-specific capture. On Linux it uses ashpd to request a PipeWire screencast via XDG Desktop Portal, exposing a file descriptor + node ID to `pipewiresrc`. On macOS and Windows it reports the primary display's size (`query_primary_display_size()`: `GetSystemMetrics` on Windows, CoreGraphics on macOS, 1920x1080 when the query gives nothing) and leaves capture to GStreamer's own elements (`d3d11screencapturesrc` on Windows; `screencapturesrc`, else `avfvideosrc`, on macOS). No test of either is recorded: a Mac did cast to a tablet by hand on 25 December 2026 (`CHANGELOG.md`), nothing more. `CaptureConfig` carries node ID, fd, resolution and framerate into the pipeline constructors.

**Workspace dependencies**: All internal crate references use `{ workspace = true }`. Path mappings are defined once in the root `Cargo.toml`. When moving or adding a crate, update only the root `Cargo.toml`.

**Platform gating**: Miracast Wi-Fi Direct (`wifi_direct.rs`, and the Wi-Fi Direct paths in `session.rs`) and PipeWire capture are gated with `#[cfg(target_os = "linux")]`. Gating the module is not enough — gate every import it needs and every caller, or the fix trades a hard error for unused-import warnings, which are errors under `-D warnings`. A `cross-platform-check` CI job on macOS and Windows, and an `MSRV` job on 1.88.0, both cover `--workspace` minus `openplay-pipeline`, `-sender`, `-receiver` and `-app` — so a new crate is covered automatically and only a GStreamer/PipeWire-dependent one belongs in the exclusions. Those four are compiled on macOS by a second step of the same job (GStreamer from Homebrew) and built, linted and tested on Windows by the `windows-test` job. Do not substitute `cargo check --target` from Linux for the cross-platform job on crates with C dependencies (`ring`, `aws-lc-sys`) — those fail for unrelated reasons.

**The MSRV is 1.88**, in both `Cargo.toml` and CI's `MSRV` job; change them together. Older toolchains fail at dependency resolution.

**Crypto constants must be verifiable**: `srp.rs` pins the SRP group's properties (bit length, primality, safe-primality, generator) *separately* from the protocol round-trip, and checks it against a rearrangement of RFC 3526's formula in a test (which pins the top and bottom of the value, not the middle — the primality tests cover that). A round-trip test alone passes happily with a wrong shared constant — that is how the original fabricated group survived. Read `docs/crypto.md` before touching `openplay-airplay`.

### Where the crates live

`crates/` groups the crates by layer: `core/` (common, protocol, crypto, crypto-jni), `net/`
(signaling, discovery, reach, local-send), `media/` (capture, pipeline, captions), `protocols/` (airplay,
airplay-rx, airplay-rx-jni, miracast, dlna, vnc, airdrop, ipp), `abilities/` (openplay-abilities), `ui/`
(openplay-ui) and `apps/` (openplay-app, openplay-sender, openplay-receiver). `tools/` holds
`openplay-relay`, `openplay-nekodrop-plugin` and the test-only `uxplay-ref`. Crate names did not change, only folders; paths are set once
in the root `Cargo.toml`. Planned crates (`openplay-link`, `openplay-platform`, one per ability) get a folder only when the crate is created; do not add README-only placeholder folders under `crates/`. The plan for what comes next is `docs/restructure-plan.md`.

### Crate responsibilities at a glance

| Crate | What it owns |
|---|---|
| openplay-app | Binary `openplay`: the PC app with the Share, Receive and Remote view pages, the status icon (Linux tray through `ksni`; macOS menu bar and Windows task bar through `tray-icon`, `tray_native.rs`: tried by script on one Mac; on one Windows 10 computer a click on the icon brought a closed window back, its menu never run there. On Windows the window is cloaked, not hidden: `hide_windows.rs`), and the command line (`list`, `cast`, `view`) |
| openplay-sender | Library and binary: UI (egui, `app/`), receiver list, calls into `casting/` (one file per protocol; `casting/openplay/` split by concern, with the code proof in `handshake.rs`) |
| openplay-receiver | Library and binary: egui window (waiting page, prompt, code, video, fullscreen, stats), plus `net/` (`gate.rs` holds Allow and the code) — mDNS advertisement, TLS signaling server, the session loop and the ability handlers. Also starts UxPlay (`uxplay.rs`) and OpenPlay's own AirPlay receiver (`airplay_rx.rs`), each behind its own switch |
| openplay-airplay | AirPlay protocol (sending): HAP pairing, SRP-6a, NTP, mirror stream, TLV8, `raop/` for Sound Only, plus uncalled `fairplay.rs` |
| openplay-airplay-rx | OpenPlay's own AirPlay receiver, a Rust port of UxPlay 1.73.7 with FairPlay (decision of 22 Dec 2026, `docs/crypto.md`). Pairing, the Allow gate, RTSP, mirror decryption, mDNS and a loopback cast are built and tested; wired into the receiver behind its own switch, off by default (`crates/apps/openplay-receiver/src/airplay_rx.rs`; or try the crate alone with `--example airplay_rx`); one real Apple device has mirrored through it, on Android (25 Dec 2026, `docs/evidence/android-airplay/`), never on the desktop receiver. Plan and record: `docs/airplay-rust-receiver.md` |
| openplay-airplay-rx-jni | `openplay-airplay-rx` behind a handle-based facade and `Java_org_openplay_core_airplay_AirPlayNative_*` JNI functions, for the Android app's "Receive from Apple devices" page (`android/core-airplay`, `app/.../airplay/`): events as text lines, frames copied once into the `MediaCodec` input buffer, release times from `playout.rs`. One real Apple device mirrored to an Android 8.1 tablet through it on 25 Dec 2026 (`docs/evidence/android-airplay/`); sound is not built |
| uxplay-ref | In `tools/`, test-only: compiles UxPlay's C so `openplay-airplay-rx` tests can compare with it byte for byte; never linked into a binary |
| openplay-miracast | Miracast protocol: RTSP, WFD params, Wi-Fi Direct (Linux) |
| openplay-dlna | "Play a file on a TV": SSDP discovery of UPnP/DLNA MediaRenderers, AVTransport over SOAP, and a one-file HTTP server (random path, Range). Never tried on a real TV |
| openplay-pipeline | GStreamer pipeline construction for all three protocols, encoder probing, and `webrtc.rs` — SDP offer/answer and trickle ICE over `webrtcbin` |
| openplay-captions | Live captions on the device: the engine trait, the text cleaning, the bounded audio queue and the pinned-model check, plus the model download (`download` feature) and the Whisper provider (`whisper` feature). Called only by a receiver built with a captions feature; off by default, in no release build (`docs/live-captions-design.md`) |
| openplay-vnc | View-only VNC (RFB) client core for Remote view: connect over any async stream, get RGBA frames; sends no input. Tested against a scripted in-process server only (`docs/vnc-design.md`) |
| openplay-airdrop | Receiving files from Apple devices over AirDrop, the part above the radio link, open "Everyone" mode only: mDNS `_airdrop._tcp` on one named interface, HTTPS with `/Discover`, `/Ask` and `/Upload`, its own bounded readers for the property list and the cpio archive, the one-question consent gate, and saving without overwriting. A library and the example `airdrop_probe`; called by no app. Tested in one process only; never tried with an Apple device |
| openplay-ipp | "Print Inbox": a driverless IPP printer on the local network (plain HTTP, `_ipp._tcp` over mDNS), PDF and JPEG only. A job waits in a private spool folder and reaches the caller as one question; only the caller's `accept` saves it, with Quick Send's name and never-overwrite rules, and no timer accepts. Called by no app, only by its example `ipp_probe`. Tested in one process only (`tests/loopback.rs`), on macOS only; never tried with a real phone |
| openplay-signaling | TLS WebSocket signaling client (sender side) and server (receiver side) |
| openplay-reach | Reach through a relay (#99), client side: Reach ID, relay messages, `ReachClient` (park as receiver, connect as sender). Used by `net/reach.rs` in the receiver and `casting/openplay/reach.rs` in the sender; never tried between two networks |
| openplay-nekodrop-plugin | In `tools/`: a program the Windows app NekoDrop runs as a plugin (its documented JSON lines on stdin and stdout; none of NekoDrop's code is used). It shows OpenPlay receivers as NekoDrop devices and passes the files of a send on, as bytes, through `openplay-local-send`'s client to 127.0.0.1. The token comes from NekoDrop's `secret` setting only. Tested in one process against a real endpoint; never run under NekoDrop, never run on Windows by a person. Packed by `packaging/windows/pack-nekodrop-plugin.ps1` |
| openplay-local-send | Quick Send for helper programs on the same computer: messages, handshake (both ends prove the token, which is never sent), limits, the listener on 127.0.0.1, the private folder the bytes wait in, and a blocking client. The switch, the token and the question are in `openplay-app` (`local_send.rs`, `local_send_question.rs`). Tested in one process only, never with a real helper program (`docs/local-send.md`) |
| openplay-relay | In `tools/`, not `crates/`: the self-hosted Reach relay binary. Pairs by ID, copies bytes it cannot read, never logs an address or an ID. See `docs/relay-design.md` |
| openplay-discovery | mDNS advertisement and browsing for OpenPlay, AirPlay, and Miracast |
| openplay-protocol | `SignalingMessage` enum and state machines — the wire format for OpenPlay signaling |
| openplay-crypto | Self-signed ECDSA P-256 cert lifecycle, `tls.rs` (server, pinned and unpinned client configs) and `pairing.rs` (approval code, remembered devices) |
| openplay-crypto-jni | `pairing.rs` (compiled in with `#[path]`) behind a handle-based facade and `Java_org_openplay_core_crypto_Pairing_*` JNI functions, for the Android app (#184): code exchange and remembered-device check, one guess per handle, receiver code made inside its handle. Tested on the host, from a desktop JVM, and in the Android app on an x86_64 emulator; never tried on an arm64 phone |
| openplay-ui | Theme and widgets of both windows (egui only) |
| openplay-capture | Screen capture abstraction; PipeWire/XDG Portal on Linux |
| openplay-common | `AppConfig` (TOML), XDG paths, logging init, shared constants |
| openplay-abilities | `Ability` enum, per-device grants (session by default, "always" only for Link/Files), the exclusive ability consent prompt, and the OS service traits with fakes, plus the `quick_send`, `clipboard`, `input`, `camera_link`, `notice_sync` and `link` modules. Called by both apps (see Project status); its own tests are in-process with fakes |

Non-crate directories: `android/` (the Android app, Gradle), `fixtures/` (test vectors shared by the Rust and Kotlin tests; written by Rust tests, never edited by hand), `third_party/` (vendored UxPlay, never edited in place) and `patches/` (the patches applied to a copy of it), `data/` (desktop entries, autostart entry, AppStream metainfo, icons, and the D-Bus policy file Wi-Fi Direct needs), `flatpak/` (manifest), `packaging/` (`build-deb.sh`, which CI runs in the release build job, the macOS `.dmg` script and the Windows installer), `scripts/` (checks, builds and test runs: `scripts/README.md`), `docker/` (the CI image), `docs/`, `.github/` (workflows, issue forms, the PR template).
