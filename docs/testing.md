# Testing

Four tiers. A green run of an upper tier means less than it sounds like, so
each is said plainly.

**No cast between two computers is fully recorded.** Casts were made by hand in
December 2026: from Linux to Windows and to an Android tablet, and from a Mac to a
Linux laptop and to the tablet. They connected and showed a picture, but no run is
kept with the logs of both ends. Quick Send without a cast is recorded
(`docs/evidence/quick-send-files-only/`). No Miracast cast to a real device is on
record. For AirPlay, transient pairing was reported working against a Mac in issue #27
(not independently reproduced), and no AirPlay video has been confirmed.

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
- `crates/media/openplay-pipeline/tests/data_channel_loopback.rs`: data channels
  on a real peer connection: the base channel, channels opened later by either
  peer with no new offer, an ability message both ways, a refused label, a
  duplicate label, a peer that floods the queue, and that `send` refuses a
  message over the size limit. A *received* message over the limit is not
  tested end to end (it needs a raw peer).
- `crates/media/openplay-pipeline/tests/quick_send_loopback.rs`: a Quick Send
  transfer (a file, and a folder with a 3 MiB file and a sub-folder) over a
  real `files` data channel, checked byte for byte; and a channel that closes
  in the middle of a file, after which no half file is left. One process, one
  machine.
- `crates/media/openplay-pipeline/tests/data_only_loopback.rs`: a session with data
  channels only, as Quick Send without a cast uses it.
- `tools/openplay-relay/tests/`: the relay itself, and the
  signaling, Allow and the code of an OpenPlay session through it. No video.
- `crates/net/openplay-local-send/src/tests.rs`: Quick Send for helper programs,
  over real sockets on 127.0.0.1: who gets in, what goes out, the bytes and
  their copies. No helper program, no window and no receiver takes part.
- `crates/protocols/openplay-airdrop/tests/loopback.rs`: the AirDrop receiver
  over real TLS on the loopback interface, against a minimal sender written for
  the tests: accept, refuse, busy, cooldown, time limits, hostile uploads and
  malformed requests. No Apple device and no AWDL link takes part.
- `crates/media/openplay-pipeline/tests/webrtc_loopback.rs`: WebRTC, video and
  video with audio, using test sources instead of the screen. Needs the GStreamer
  `nice` plugin (`gst-inspect-1.0 nice`); the test fails up front without it.

```bash
cargo test -p openplay-signaling --test loopback
cargo test -p openplay-pipeline --test webrtc_loopback
```

- `crates/media/openplay-pipeline/tests/pipeline_lifecycle.rs` (Linux only):
  each pipeline builds, runs on `videotestsrc`, stops to Null with nothing on
  the bus, and is freed after drop (checked with a weak reference, 10 s limit).
  Covered: `SenderPipeline`, `AirPlaySenderPipeline`, `MiracastSenderPipeline`
  (real UDP packets read on loopback), `ReceiverPipeline` (idle, no sender).
  The tests skip with a message when `x264enc` or another required element is
  missing, but fail without `nice`. Tests: `sender_pipeline_runs_on_test_source_and_stops_cleanly`,
  `sender_pipeline_builds_and_drops_without_starting`,
  `airplay_sender_pipeline_delivers_byte_stream_and_stops_cleanly`,
  `miracast_sender_pipeline_sends_rtp_ts_over_udp_and_stops_cleanly`,
  `receiver_pipeline_starts_idle_and_stops_cleanly`,
  `receiver_pipeline_start_and_drop_without_stop_frees_it`.
  The three sender constructors always build `pipewiresrc` (no seam), so the
  tests swap that one element for `videotestsrc` in the built graph; everything
  after it is production code. `SoundSenderPipeline` has no lifecycle test here;
  `webrtc_loopback.rs` runs it.
- `openplay-ui` has headless egui tests (`egui::Context::run`, no window) in
  `crates/ui/openplay-ui/src/lib.rs`; `openplay-app` has command line, tray menu
  and config tests in `cli.rs`, `tray_model.rs` and `main.rs`.

`cargo test --all` runs tiers 1 and 2 together.

### Coverage report

`.github/workflows/coverage.yml` runs `cargo llvm-cov --workspace --locked` by
hand (`workflow_dispatch`), weekly, and on a change to the workflow itself. It
uploads `lcov.info` and puts the text summary in the job summary. It is a
report, not a gate: the step has `continue-on-error`, nothing requires it, and
no threshold is enforced. To run it locally: `cargo install cargo-llvm-cov`,
then `cargo llvm-cov --workspace --locked --summary-only`.

## 3. Real desktop, one machine, by hand

Needs a real session (portal, PipeWire, GPU). These are run by hand and, where
they are tests, marked `#[ignore]`:

```bash
# Screen or window portal: shows what the portal hands back
cargo run -p openplay-capture --example portal_probe

# Pair-setup against a real AirPlay receiver (needs one on the network)
cargo run -p openplay-airplay --example pair_probe -- 192.168.1.11:7000

# Camera Link: an app sees the webcam only while it streams (Linux, needs a
# desktop session with PipeWire)
cargo test -p openplay-pipeline --test camera_link_pipeline -- --ignored

# A longer picture-quality table, to compare two builds. A measurement, not a check
cargo test -p openplay-pipeline --test picture -- --ignored --nocapture

# Stops hundreds of casts with open channels, a minute each: the crash of #228
cargo test -p openplay-pipeline --test quick_send_loopback -- --ignored many_casts
cargo test -p openplay-pipeline --test quick_send_loopback -- --ignored casts_stopped_together

# macOS: adds a real, empty display for 3 seconds, then also takes pictures of it
# (the second needs the Screen Recording permission)
cargo test -p openplay-capture -- --ignored --nocapture a_real_extra_screen
cargo test -p openplay-pipeline --lib -- --ignored --nocapture a_real_second_screen

# macOS: shows two real notifications, as Notice Sync does
cargo test -p openplay-abilities -- --ignored real_notice

# "Print Inbox" is announced on the real network, and gone when it stops
cargo test -p openplay-ipp -- --ignored

# Downloads the real default captions model (78 MB, uses the network)
cargo test -p openplay-captions --features download -- --ignored real_download

# whisper.cpp prints nothing to stderr. Needs ggml-tiny.bin
OPENPLAY_WHISPER_TEST_DIR=<folder> cargo test -p openplay-captions --features whisper --test whisper_stderr -- --ignored

# Real captions engine in the receiver. Needs ggml-tiny.bin and jfk.wav
OPENPLAY_WHISPER_TEST_DIR=<folder> cargo test -p openplay-receiver --features captions-whisper -- --ignored --nocapture
```

Add each new `#[ignore]` test to this list with its command and what it proves.

## 4. Two real machines, by hand

Run the receiver on one machine and the sender on another, on one LAN, and
cast. This is a manual checklist and nothing automates it: follow
[two-machine-test.md](two-machine-test.md) and report what happened in an issue. A
run counts as this tier only with the logs of both machines and a photo.

## Before pushing: `scripts/check`

Runs CI's main steps in CI's order: fmt, clippy with `-D warnings`, the agent and
docs checks, the tests, and a release build. What your machine cannot run is printed
as SKIPPED. The few checks only CI runs are named in
[contributing.md](contributing.md#the-commands-ci-runs).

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

## The Android app

The plain Kotlin modules need Java 17 and no Android SDK. The interop scripts run the
Kotlin code against the Rust code on one machine and also need cargo.

```bash
./android/gradlew -p android test
scripts/android-net-interop
scripts/android-pairing-interop
scripts/android-reach-interop
scripts/android-share-interop
```

More is in [android/README.md](../android/README.md).

## Regression tests by name: `scripts/regression`

[`docs/qa/regression-tests.txt`](qa/regression-tests.txt) lists one test per
bug or rule that must never come back, each with an id (RG01...) and the issue
it guards. `cargo test --all` already runs them; this runs them by name and
fails when a listed test is renamed or deleted, because a cargo filter that
matches nothing prints "0 passed" and exits 0.

```bash
scripts/regression            # build and run every listed test (needs GStreamer)
scripts/regression --no-gst   # skip crates that need GStreamer
scripts/regression --list     # only check each test still exists (CI runs this)
```

When a fix lands with a test, add its line in the same PR.
