# Android app: how it is built inside

For people who work on the code in [`android/`](../android/README.md). What the two apps
do, how to install them, how to build them and what has been tried is in
[`android/README.md`](../android/README.md). The design and its decisions are in
[`android-receiver-design.md`](android-receiver-design.md). Issue numbers are those of the
OpenPlay repository.

This page holds the rules of each module, how it matches the Rust code, and what each
test proves. Paths are from the root of the repository, and `src/main/...` paths are
inside `android/app/`.

On this page: [modules](#what-is-here), [build and test](#build-and-test),
[known differences from Rust](#known-differences-from-rust),
[signaling server limits](#signaling-server-limits-core-net), [gate](#gate-rules),
[abilities](#ability-rules-core-abilities), [Reach](#reach-core-reach),
[the receiver](#the-receiver-in-the-app),
[Share screen](#share-screen-core-sender-and-the-phone-app),
[live captions](#live-captions), [what is missing](#what-is-missing).

## What is here

| Module | What it holds |
|---|---|
| `core-protocol` | Pure Kotlin/JVM, no Android classes. Every `SignalingMessage` with a JSON codec that writes the same bytes as Rust, `validate()` with the same limits, `checkName`, and the receiver `Gate`: Allow, then the code or a remembered proof, one guess per Allow, `busy` for a second sender, cool-down, and the replies sent before Allow. |
| `app` | The Android app (needs the SDK), in two flavours from one source tree ([design note](android-receiver-design.md), section 9b). `phone` (`org.openplay`) receives and shares; `board` (`org.openplay.board`) only receives. Both receive through `src/main/.../receive/` (see "The receiver in the app" below). Code shared by both is in `src/main`; Share code goes in `src/phone`, package `org.openplay.app.share`, and never in `src/main`. Depends on every module below except `core-drawing`; `core-sender`, `core-input`, `core-camera` and `core-notices` are dependencies of the phone flavour only. No AndroidX; libwebrtc is the one library. |
| `core-crypto` | Pure Kotlin/JVM. `Pairing`: the native methods of `crates/core/openplay-crypto-jni`, loaded only by `Pairing.load(<absolute path>)`. `JniPairingEngine`: the gate's `PairingEngine` over them, one call per method, so the real `pairing.rs` keeps every handle rule. `PairedSendersFile`: the remembered senders in Rust's `PairedStore` format (`paired-senders.json`, keys without colons in lower case, sorted; file 0600, directory 0700; a damaged file is moved aside and is an error, never read as empty). |
| `core-net` | Pure Kotlin/JVM, no library beyond the JDK. `ReceiverIdentity`: a self-signed ECDSA P-256 certificate and key, saved as `openplay.crt.pem` / `openplay.key.pem` (key 0600, directory 0700) and loaded again; `Fingerprint.of` in the exact Rust format. `SignalingServer`: the TLS WebSocket server with the limits of `server.rs` (table below), handing each validated message to the thread that runs the `Gate` and offering a `GateTransport` for its replies. `ReceiverAdvertiser`: an interface only; the app's `NsdReceiverAdvertiser` implements it. `ReceiverSession`: the session loop joining the server's events to the `Gate` on one thread, with the person's taps (`decide`, `endSession`) posted to the same thread; messages other than the gate's go to the media layer only for a sender let in. It never logs a status or a message. |
| `core-abilities` | Pure Kotlin/JVM, depends on `core-protocol` only. The ability rules of `crates/abilities/openplay-abilities` (`ability.rs`, `grants.rs`, the traits of `platform/mod.rs`), shared by Quick Send, Shared Clipboard, Pick Up, Notice Sync and touch control (#195-#199): `Ability` and its wire names, per-device grants (session by default, "always" only for `LINK` and `FILES` and only for a remembered device), and the one ability consent prompt (see "Ability rules" below). |
| `core-links` | Pure Kotlin/JVM, no library beyond the JDK (and `core-protocol` for `checkName`). Shared Clipboard and Quick Send on their data channels: every frame of the `clipboard` and `files` channels, both ends of each, the same limits, refusals and timeouts as Rust, file name sanitising, and `DirectorySink` (a folder that is never overwritten or left). Also Pick Up's link check, pending-link prompt and `link` channel (`pickup/`, see "Pick Up (core-links)" below). Driven through `DataChannel`, which the app implements over its WebRTC library; WebRTC itself is not here. See "Shared Clipboard and Quick Send (core-links)" below. |
| `core-notices` | Pure Kotlin/JVM, no Android classes (issue #198). The phone side of Notice Sync, ported from `crates/abilities/openplay-abilities/src/notice_sync`: `sanitize` with the same cleaning and limits, `AppAllowList` (empty by default), and `NoticeSource`, which applies the computer's checks in its order (grant, shape, allow list, per-app and global rate limits on an injected clock) so that nothing is sent for an app the person did not allow. Section "Notice Sync (core-notices)" below. |
| `core-input` | Pure Kotlin/JVM, no Android classes (issue #199), depends on `core-abilities` and `core-links`. The phone's half of touch control: `SenderInput` ported from `input/sender.rs`, the host's limits (`InputLimits`, `checkButton`), `TouchTrackpad` (touches to relative motion, left click, long-press drag and two-finger scroll), and `TouchControl`, which releases everything on Stop, on revoke and when the link drops. Section "Touch control (core-input)" below. |
| `core-camera` | Pure Kotlin/JVM, no Android classes (issue #191). Camera Link, the phone as the computer's webcam, ported from `crates/abilities/openplay-abilities/src/camera_link`: `StreamParams` with the same limits, `FrameQueue` and `Watchdog`, the computer's `CameraLink` session, and `CameraShare`, the phone's end, which opens the camera only after the computer's Allow and never sends a frame the computer would refuse. The camera is the `CameraCapture` interface. Section "Camera Link (core-camera)" below. |
| `core-drawing` | Pure Kotlin/JVM, no library beyond the JDK (issue #193). Presenter drawing over the video, ported from the receiver window (`crates/apps/openplay-receiver/src/window/annotate.rs`, `annotate/tidy.rs`, `layout.rs`): `Board` (strokes per sender, the five pens, undo on any tile, clear, the stroke and point limits, the 1-pixel step), `Tidy` (a finished stroke snapped to a line, arrow, box or ellipse), `Mapping` (where the picture goes in a view, letterboxed on whole pixels, and a touch to 0..1 across the picture and back) and `Presenter` (two fingers make no ink, Draw needs a sender, the spotlight order). Local only: nothing is sent or saved. **No app uses it yet.** Section "Drawing (core-drawing)" below. |
| `core-reach` | Pure Kotlin/JVM, no library beyond the JDK (issue #200, EXPERIMENTAL). The client side of Reach, ported from `crates/net/openplay-reach`: `ReachId` (generate, parse with the same forgiving typing, the same check character), `RelayAddress` (`wss://`, `ws://` only for a loopback IP), the relay's control messages (`RelayMessage`, `ConnectRequest`, read by its own copy of `StrictJson`), and `ReachClient`: `park()` as a receiver (then `Parked.paired()`), `connect(id)` as a sender, each giving a `RelayPipe` (binary WebSocket frames as a byte stream) over JDK TLS and its own WebSocket client. `ReachTarget.typed` is the only way to make a sender's target, and connects once. Also `ReachReceiver`, the app's receiving switch, the typed STUN server and the wording on screen. Depends on `core-net`; `core-sender` depends on it. See "Reach (core-reach)" below. |
| `core-airplay` | Pure Kotlin/JVM, no library beyond the JDK. `AirPlayNative`: the native methods of `crates/protocols/openplay-airplay-rx-jni` (OpenPlay's Rust AirPlay receiver; no AirPlay, pairing or FairPlay code is written in Kotlin), and `AirPlayEvent`, the lines it reports. The app's `airplay/` package (both builds) is the "Receive from Apple devices" page: `AirPlayReceiver` (Allow, the code, remembered devices only when ticked, files 0600), `AirPlayDecoder` (`MediaCodec` hardware H.264 onto a surface, low-latency options tried from most to least, each frame released at the time Rust gives) and `AirPlayActivity`. Runs only while the page is open. One real Apple device mirrored to a Lenovo TB-X304L (Android 8.1) on 25 Dec 2026 (`docs/evidence/android-airplay/`); no sound. `./gradlew :core-airplay:test -Popenplay.airplayJniLib=<path>` calls the real Rust library. |
| `core-media` | Android library (needs the SDK, built only where one is found, like `app`), issue #183/#188. The one WebRTC dependency, `io.github.webrtc-sdk:android` (libwebrtc m150, BSD-3; checks in the [design note](android-receiver-design.md), section 17). `ReceiverMedia` answers the sender's offer for one admitted sender, held to H.264 and Opus (and the answer checked by core-protocol's `SdpCodecs`), trickle ICE both ways as `SignalingMessage`s, video to a `VideoSink`, and `stats()`. Instrumented tests only (`am instrument`, JUnit 3, no AndroidX); `InteropTest` answers the real Rust sender pipeline (`openplay-pipeline` example `offer_to_android`) and decoded 1280x720 H.264 at 30 fps on the emulator. Used by `app` in both flavours (#188); the board build is shrunk by R8 so libwebrtc's `ScreenCapturerAndroid` is not in it (see "The board check"). Never run on a phone. |
| `core-sender` | Pure Kotlin/JVM (issues #190, #192). The phone as a **sender**: `ReceiverTarget` with two types, `Discovered` (from `_openplay._tcp`, TLS pinned to its `fp`, no fallback) and `Manual` (typed address, unpinned, the code binds the certificate this connection saw); the TLS pin; a WebSocket client; and `SenderHandshake`, the port of `handshake.rs`: a `session_accept` before the receiver proved the code or the remembered secret is refused, no timeout that accepts, Stop checked every 200 ms. `ShareSender` connects, sends `SessionRequest` (H.264, Opus only with sound on, the name sanitised) and runs the handshake; pairing is `JniSenderPairing` over core-crypto's JNI. See "Share screen (core-sender and the phone app)" below. |
| `core-captions` | Pure Kotlin/JVM, depends on `core-protocol` (issue #194): live captions logic, replaying `fixtures/captions/`. Used by `app` in both flavours. Section "Live captions" below. |

The Rust originals: `crates/core/openplay-protocol/src/message.rs` (wire format and
limits) and `crates/apps/openplay-receiver/src/net/gate.rs` (the gate).

Pairing cryptography is not written in Kotlin. The gate calls it through
`PairingEngine`, which has the same shape as the JNI crate `openplay-crypto-jni`
(its README lists the methods); `core-crypto`'s `JniPairingEngine` is the real one.
`GateTest` uses a fake engine that keeps the JNI's handle rules.

## Build and test

The commands are in [`android/README.md`](../android/README.md#build-it); this part is
the detail behind them.

`:app` and `:core-media` are in the build only when an Android SDK is found:
`ANDROID_HOME`, `ANDROID_SDK_ROOT`, or `sdk.dir` in `android/local.properties`
(`android/settings.gradle.kts`). Without one the other modules build and test as
before, and `./gradlew :app:...` fails with "project 'app' not found".

Versions: Gradle 9.9.4 from the wrapper; Android Gradle plugin 9.5.3 (Google's Maven;
needs Gradle 9.6 or later and JDK 17, supports up to API 37), with its built-in Kotlin,
so there is no `kotlin-android` plugin; Kotlin 2.5.0 comes from the `kotlin.jvm` plugin
declared next to it in `android/build.gradle.kts`. `compileSdk` and `targetSdk` 36,
`minSdk` 26 (the `java.nio.file` and `java.util.Base64` that `core-net` uses arrive in
26). AGP fetches SDK Build-Tools 36.0.0 if it is missing and the licences are accepted.

CI has two workflows. `.github/workflows/android-core.yml` has no SDK: it tests the plain
modules and runs `scripts/android-net-interop`, `scripts/android-pairing-interop` and
`scripts/android-reach-interop`. `.github/workflows/android-app.yml` builds the native
libraries and both debug APKs, runs the board check, the unit tests and the lint of both
flavours and `scripts/android-api-check`, and uploads the APKs (debug key, not for
distribution). No workflow runs `scripts/android-share-interop` or an instrumented test.
Three of the app's unit tests, about received files, need POSIX file permissions and so
fail on Windows.

### The board check

**The board cannot capture, and a check fails the build if it could.**
`verifyBoardDebugNoCapture` and `verifyBoardReleaseNoCapture` (run by `check`)
read the board's *merged* manifest and fail on `RECORD_AUDIO`, `CAMERA`,
`CAPTURE_AUDIO_OUTPUT`, `CAPTURE_VIDEO_OUTPUT`, `CAPTURE_SECURE_VIDEO_OUTPUT`,
`FOREGROUND_SERVICE` or any `FOREGROUND_SERVICE_*` permission, and on any
`<service>` with a `foregroundServiceType`. They also read the board APK's dex
and fail on any reference to `android.media.projection` (MediaProjection needs
no permission, only the dialog, so the manifest alone cannot show it) or to
`org.openplay.app.share`, `org.openplay.core.sender`, and the packages and platform
classes of Notice Sync, the camera and the Reach page (`FORBIDDEN_DEX_TYPES` in
`android/app/build.gradle.kts`). A library that brings one of these in fails it too,
because the merged manifest and the final dex are what is read.

The board receives video through libwebrtc (`core-media`), whose AAR contains
`org.webrtc.ScreenCapturerAndroid`, a MediaProjection user. So every board
variant, debug included, is minified by R8 with `android/app/board-r8.pro`: it keeps
every class of ours and of libwebrtc (their native code finds them by name over
JNI) except `ScreenCapturerAndroid`, the `Camera1*`/`Camera2*` capturers and their
inner classes, with no obfuscation or optimisation. The check reads the shrunk dex,
so nothing slips by: take the exclusion out of `board-r8.pro`, or turn minify off, and
`verifyBoardDebugNoCapture` fails on `Landroid/media/projection/`. The phone
build is not shrunk. libwebrtc also needs `org.jni_zero.**`, which its native
code looks up while loading: without it the board app aborted on the first
cast (emulator, #188). The same check therefore also fails if the shrunk dex
lacks `org.jni_zero.JniZero`, `org.webrtc.PeerConnectionFactory` or
`org.openplay.core.crypto.Pairing`.

### Fixtures

The tests read the shared vectors from the repository's `fixtures/` folder directly;
they are never copied. Point a run at another copy with
`-Popenplay.fixtures=/path/to/fixtures`.

Each test folder has a README that lists its files; the main ones, and what they
need:

- `ProtocolFixturesTest`: one test per case in `fixtures/protocol/messages.json`,
  `inputs.json` and `check_name.json`. The single skip is `array_form_rust_quirk`,
  which `fixtures/README.md` allows a port to refuse.
- `GateTest`: the gate against the fake engine (right code, wrong code, broken
  SPAKE2 message, one guess per Allow, cool-down, `busy` for a second sender,
  replayed proofs, answers nobody asked for, remembered devices still need Allow,
  remembering, deny, withdraw, only the owner ends a session).
- `CodecEdgeTest`: inputs not yet in the fixtures, with the answers of the real
  Rust code (see the class comment). They belong in
  `crates/core/openplay-protocol/tests/fixtures.rs`.
- `ReceiverIdentityTest` (core-net): `Fingerprint.of` against
  `fixtures/crypto/certificate_fingerprint.json` (written by
  `cargo test -p openplay-crypto fixtures`, including a real `CertificateManager`
  certificate), the certificate's fields (v3, P-256, ecdsa-with-SHA256, CN, DNS
  name, validity, self-signature), saving and loading, file modes, a key readable
  by others tightened, half an identity replaced, a key of another certificate
  refused.
- `SignalingServerTest` (core-net): every limit in the table below, against a
  hand-written TLS WebSocket client with a pinned trust manager.
- `SignalingServerHardeningTest` (core-net): one regression test per finding of
  the security audit: a peer that stops reading cannot stall the timers or
  `close()` (H1); trickling one TLS record through a slow relay does not stretch
  the hello deadline (M1); an unbounded event queue is refused, and `close()`
  with a stalled consumer leaves no connection threads (M2); a decoder exception
  drops the message, not the connection (L1, with a throwing decoder put in:
  no real input is known to cause one); a thread that cannot start does not stop
  the server (L2); a CBC suite is refused (L3).
- `SignalingLimitsTest` (core-net): reads the constants out of
  `crates/net/openplay-signaling/src/server.rs` and `lib.rs` and compares them
  with the Kotlin defaults, so the two cannot drift apart.
- `RustClientInteropTest` (core-net): **skipped** unless
  `-Popenplay.rustProbe=<path>` names the built
  `crates/net/openplay-signaling/examples/pinned_probe.rs`;
  `scripts/android-net-interop` builds it and runs this class. The real Rust
  client (`SignalingClient` with `client_config_pinned`) connects pinned, its
  `session_request` decodes in Kotlin and encodes back byte for byte as Rust sent
  it, and the reply reaches Rust; the fingerprint in lower case without colons
  works too; with a wrong fingerprint Rust refuses ("certificate fingerprint
  mismatch") and nothing reaches the server's queue.
- `ReceiverSessionTest` (core-net): the session loop over the real server with a
  stand-in engine: Allow then the right proof, media messages only after that, a
  wrong proof and a second guess, `busy` for a second sender, a sender that leaves
  takes its code with it, nothing logged holds the code; a `ping` from a sender
  let in is answered with a `pong` holding this device's clock and never reaches
  media; the media layer is told once when a sender leaves by `session_end`, by
  End, by its connection closing, or by the session closing.
- `CastSessionsTest`, `CastStatusTest` (app, JVM unit tests, both flavours): media
  only for a sender let in, one engine shared and freed after the last cast,
  every way out frees the media, a failed media path ends the session, an
  interrupted one after 10 s unless it comes back; no live status says "ended",
  "failed", "stopped" or "error"; the Second Screen size to pick for a screen.
- `PairedSendersFileTest` (core-crypto): the file as serde_json writes it, read
  back from a Rust-written one, modes, a damaged file kept aside, forget all.
- `JniPairingEngineTest` (core-crypto): **skipped** unless
  `-Popenplay.jniLib=<path to libopenplay_crypto_jni>`. The real handles: one
  guess, a receiver never proves first; the `Gate` with them, right code,
  remembered next time with Allow still asked, wrong code then a right one on
  the same Allow refused.
- `RustSenderInteropTest` (core-crypto): **skipped** unless both
  `-Popenplay.jniLib` and `-Popenplay.rustSender=<path>` name the built library
  and `crates/net/openplay-signaling/examples/pairing_probe.rs`;
  `scripts/android-pairing-interop` builds both and runs it with
  `JniPairingEngineTest`. The probe makes the Rust sender's pairing calls in the
  order of `openplay-sender`'s `handshake.rs` (that function is private to its
  crate, so this is a mirror, not the sender's own code): it waits for Allow,
  types the code Kotlin shows, and believes the accept only after the receiver's
  proof. Also a wrong code, a wrong then a right guess on one Allow (refused), a
  second sender (`busy`), and a remembered sender (Deny refuses it, Allow lets it
  in by the secret with no code).
- `RustReceiverInteropTest` (core-sender): **skipped** unless `-Popenplay.jniLib` and
  `-Popenplay.rustReceiver=<path to receiver_probe>` are given;
  `scripts/android-share-interop` builds both (it needs GStreamer) and runs it.
- `RustRelayInteropTest` (core-reach): **skipped** unless `-Popenplay.rustRelay`,
  `-Popenplay.rustReachProbe` and `-Popenplay.jniLib` are given;
  `scripts/android-reach-interop` builds them and runs it.
- `InputFixturesTest` (core-input): `fixtures/input/limits.json` (every host limit and
  watchdog setting, `check_button` for each edge) and `sender.json` (scripted arm,
  capture and release runs of the real `SenderInput`, state after every step).
- `CryptoFixturesTest`: **disabled**. `fixtures/crypto/*.json` need the real
  SPAKE2, so they are checked by `cargo test -p openplay-crypto-jni` and the JNI
  smoke script until a JVM test can load the library.

When `message.rs`, `pairing.rs` or `PROTOCOL_VERSION` changes, the Rust fixture
tests fail until the fixtures are regenerated (`fixtures/README.md`); then these
tests fail until the Kotlin is changed to match.

## Known differences from Rust

Kotlin refuses some text that serde accepts. No OpenPlay build sends any of it:

- the `*_rust_quirk` cases in `fixtures/protocol/inputs.json` (the array form
  `["ping",1]`, a struct as an array, `"action":1` read as `grant`), skipped by
  that suffix as `fixtures/README.md` allows;
- a repeated *unknown* key (`{"type":"ping","timestamp_ms":1,"x":1,"x":2}`).
  serde refuses a repeated known field (`duplicate_field`), and Kotlin refuses
  a repeated key at any depth.

Not in Kotlin: Quick Send's compression ([design](quick-send-compression.md)). The
offer's compression field is ignored, so files arrive uncompressed.

## Shared Clipboard and Quick Send (core-links)

The Rust originals are `crates/abilities/openplay-abilities/src/clipboard.rs`,
`clipboard/link.rs` and `quick_send/`, with the receiver's channel limits from
`crates/apps/openplay-receiver/src/net/clipboard.rs`. No wire change; the bytes
are pinned by `fixtures/links/` (`fixtures/README.md`).

- `ClipboardLink` / `ClipboardChannel`: start frame `0x01` + `{"t":"text","v":1,"bytes":N}`,
  data frames `0x02`, 64 KiB at most, 16 KiB a frame; off by default, Clipboard
  grant checked on every item, secrets never sent, no echo of an automatic
  copy, 5 items per 10 s each way; the channel closes after 3 items in a row no
  honest device sends, or 20 refused in a row.
- `Frame`, `Sender`, `Receiver`, `QuickSend`: the `files` frames; 100 files,
  2 GiB, 8 names deep, 1024 path bytes, 200 bytes a name, 512 KiB of offer;
  every transfer needs a person's Allow; 60 s without a byte fails (`stalled`),
  an offer waiting for a person never times out; a 512 KiB send window acked
  every 64 KiB; size and SHA-256 checked before a file gets its name.
- JSON is read by `StrictJson`, written to accept exactly what serde accepts.
  The one difference: serde's array form (`["file_begin",3]`) is refused;
  those fixture cases end in `_rust_quirk`.
- `FileSink` is how the `Receiver` writes. `DirectorySink` is the folder
  version (dest.rs). An app writing through MediaStore or the Storage Access
  Framework needs its own `FileSink` with the same rules.

Not in this module: the WebRTC binding of `DataChannel`, the prompts, the screens and
the Android clipboard. They are in the app: see "Quick Send, Shared Clipboard and
Pick Up in the app" below.

## Pick Up (core-links)

Issue #197. `org.openplay.core.links.pickup` ports `validate_link`, `LinkPrompt`
and `LinkPipe` from `crates/abilities/openplay-abilities/src/link.rs`; a hostile
link is refused in `LinkPrompt.offer`, before any prompt. Rust parses with the
`url` crate (WHATWG and UTS 46); the JDK has neither, and this port does not
re-implement them. It accepts only a strict ASCII subset whose normalised form
it can compute exactly, and refuses the rest with `LinkError.UNSUPPORTED`
(the subset is in the comment at the top of `PickUpLink.kt`).

- **Never more permissive than Rust.** `PickUpFixturesTest` replays
  `fixtures/links/pickup.json` (210 inputs, from `tests/pickup_fixtures.rs`):
  every Kotlin accept must equal Rust's, with the same URL, host and flags; any
  other Kotlin refusal must be Rust's error.
- **Known stricter cases** (Rust accepts, Kotlin refuses) are listed by name in
  `KOTLIN_STRICTER`, so a new one fails the test: international names and
  punycode (so the look-alike warning never shows here), non-ASCII paths, dot
  segments, characters Rust percent-encodes, a trailing dot, empty labels,
  `_` or `%` in a host, `https:x` / `https:///x` / backslashes, IPv6 with an
  embedded IPv4, and an empty user name (`https://@host/`).
- The prompt state machine is replayed from the same file (grant, stop,
  offer, decide, cancel, end_session). `LinkAbility.LINK` is the grant;
  `LinkOpener` is where the app's Intent goes.
- A host name over 253 characters is refused, as in Rust. The prompt's local
  network warning is Rust's `may_reach_local_network()` (also IPv4-mapped IPv6,
  100.64.0.0/10 and a one-word name); `isLocalAddress`, which the shared vectors
  pin, is unchanged.
- `LinkPipe`: one message is one link as UTF-8 text, no reply; 5 links in
  10 seconds each way; 3 refused in a row, or 20 over the limit, close the
  channel. 3 dismissed in a row stop Pick Up (the callers count).

The screens and the channel are in the app (below).

## Signaling server limits (core-net)

Each default is the Rust value (`SignalingLimitsTest` checks it) and each has a
test in `SignalingServerTest`.

| Rule (Rust constant) | Value | Where Kotlin enforces it |
|---|---|---|
| `HANDSHAKE_TIMEOUT`, TLS | 10 s | `Connection.run`: `within(...) { startHandshake() }`; the alarm kills the raw TCP socket |
| `HANDSHAKE_TIMEOUT`, WebSocket upgrade | 10 s | `Connection.run`: `within(...) { acceptUpgrade }`; the request head is also capped at 8 KiB (`MAX_REQUEST_HEAD_BYTES`, Kotlin only) |
| `HANDSHAKE_TIMEOUT`, each write | 10 s | `Connection.write`: a peer that stops reading is closed |
| `MAX_CONNECTIONS` | 16 | `acceptLoop`: `Semaphore.tryAcquire`, refused by closing, never queued |
| `MAX_CONNECTIONS_PER_IP` | 3 | `acceptLoop`: `takeIpSlot`, given back in `finally` |
| `HELLO_DEADLINE` (a valid `session_request`) | 15 s | `readLoop`: each wait for a message has an alarm at the earlier of idle and hello, until a request passes `validate()` |
| `IDLE_TIMEOUT` (no frame at all) | 120 s | `readLoop`: the same per-message alarm, so trickling bytes, even inside one TLS record, cannot stretch it |
| `KEEPALIVE_INTERVAL` (server ping) | 30 s | `writeLoop` |
| `MAX_MESSAGES_PER_SECOND` (messages and control frames, fixed 1 s window) | 50 | `readLoop` |
| `MAX_MESSAGE_BYTES`, frame and reassembled message | 64 KiB | `WebSocket.Reader.next`: refused on the frame header, before the payload is read; closes with 1009 |
| `validate()` before any state sees a message | all | `readLoop`: `SignalingCodec.read`; a bad message is dropped with no reply |
| `CLOSE_TIMEOUT` after our close | 2 s | `writeLoop`: the socket goes 2 s after our close frame |
| Reply queue, `ConnectionHandle.send` never blocks | 32 | `ConnectionHandle.send`: `offer`, false when full |
| Bounded channel to the session loop (backpressure) | caller's | `bind` refuses an unbounded `events` queue; `deliver` waits while it is full, until `close()` |
| `ACCEPT_BACKOFF`, `LISTEN_BACKLOG` | 100 ms, 1024 | `acceptLoop`, `bind` |

Also as in Rust: a client frame must be masked, RSV bits must be clear, text
must be UTF-8, a ping is answered with a pong; only TLS 1.3 and 1.2 are enabled,
with rustls's suites (TLS 1.3 AES-GCM and ChaCha20, and for 1.2 only ECDHE-ECDSA
with AES-GCM or ChaCha20, no CBC: `SignalingServer.CIPHER_SUITES`), and no client
certificate is asked for (the code authenticates the sender).

How deadlines end a connection: TLS runs on a raw TCP socket the server accepted
itself, and every alarm, and `close()`, kills that raw socket with an RST (linger
0). Nothing ever closes the `SSLSocket`: its `close()` waits for the TLS record
lock, which a writer stuck on a peer that stopped reading holds, and that once
blocked the one timer thread for good (audit H1). A connection that ends normally
is closed with a FIN, so its last frame still arrives. No exception leaves a
server thread (on Android that would end the app), and a thread that cannot be
started gives its slots back and the server keeps accepting.

The relay feed is ported too (#200): `feed(FedStream)` is Rust's
`StreamFeed::offer` (see "Reach (core-reach)"). The Rust server has no
connection-closed event; Kotlin adds `ServerEvent.Closed` for
`Gate.connectionClosed`, which Rust gets from its liveness tick.

The server only carries messages. Allow, the code and one guess per Allow stay in
the `Gate`; nothing in `core-net` answers a `session_request` by itself.

## Gate rules

- `decide(connection, prompt, accept, remember)` takes the `PromptId` from the
  status that was drawn. Every prompt and every code has a new id, so a late tap
  never answers a different question, even if a connection id is reused.
- One prompt per connection, as Rust's `prompted`: a sender that withdraws is
  closed, and a second request on a connection that was prompted gets `busy` and
  is closed.
- One gate per signaling server: connection ids restart with each server.
  `ReceiverSession.close()` stops the server and calls `Gate.close()`, which frees
  every handle, clears every prompt, code and session, and ignores every later call.
- Call `onMessage`, `decide`, `connectionClosed`, `endSession` and `close` on one thread.
  Only `status` (`@Volatile`) may be read from another.
- Any failure after Allow ends in a refusal (close, cool-down, handle freed).
  Remembering a sender is best effort, as in Rust: if the store fails, the
  right code still gets in, and the sender is asked for the code next time.
- The 800 ms arming delay on new questions (`window/question.rs`) is not the gate's:
  `core-net`'s `QuestionSlot` and `ArmedKey` hold it, and the app's screens use them.

## Ability rules (core-abilities)

`Abilities` is the Rust type of the same name, rule for rule; `fixtures/abilities/grants.json`
(written by `cargo test -p openplay-abilities fixtures`) is replayed step by step by
`AbilityFixturesTest`, comparing the result, the open prompt and every grant after each step.
`AbilitiesTest` ports the grant and prompt tests of Rust's `tests/consent.rs`.

- `request` checks, in Rust's order: the name and the device id (`checkName`), "always"
  (`AlwaysNotOffered`, `NotRemembered`), `AlreadyGranted`, then `Busy`. Only then is a prompt
  opened. Nothing is granted until `decide` gets a person's answer, and nothing times out.
- `decide(promptId, allow)` applies only to the prompt that is open; any other id is `Stale`.
  An "always" prompt whose device was forgotten meanwhile grants the session only.
- `withdraw`, `endSession` and `forgetDevice` touch one device. `endSession` keeps "always".
- The app answers on the wire itself, as `net/files.rs` does: `AlreadyGranted` → `grant`,
  `Busy` → `deny`/`busy`, other refusals → `deny`/`other`, an unknown `kind`
  (`AbilityMessage.ability == null`) → `unsupportedReply()`, and nothing at all on a connection
  the gate has not admitted.
- `RememberedDevices.of(store)` reads the gate's `RememberedSenders`, wiping the secret copy.
- The OS services (`UrlOpener`, `Clipboard`, `Notifier`, `InputInjector`, `InputCapture`,
  `VirtualDisplay`) are interfaces with no implementation; `Notice` and `InputEvent` print no
  content.

Pick Up's link check and pending-link prompt (`link.rs`) are in `core-links`. Not ported here:
the per-ability modules (`quick_send`, `clipboard`, `notice_sync`, `input`); `camera_link` is in `core-camera`.

## Notice Sync (core-notices)

The Rust side is the computer's (`notice_sync`, wired in the receiver's
`net/notices.rs`). `NoticeSource` produces `NoticeMessage.Post` /
`NoticeMessage.Withdraw`, and `NoticeChannel` writes them on the `notices` data
channel in the bytes pinned by `fixtures/notices/wire.json` (see "Touch control,
Camera Link, Notice Sync and Pick Up from the phone"). `fixtures/notices/` also pins
`sanitize` and scripted runs of `NoticeSync::handle`; `NoticeFixturesTest`
replays them. Rules the phone adds, not in Rust:

- The listener's `key` is never sent: the id is the first 128 bits of
  HMAC-SHA256(per-session random key, `key`), 32 hex characters, because a key
  can break Rust's id rule (over 64 characters, a space in the tag).
- An app not on the list is turned away before its text is read; a notice with
  `VISIBILITY_SECRET` is never sent, and one with `VISIBILITY_PRIVATE` goes only as
  its public version.
- A dismissal is sent only for an id this session sent, and at most
  `MAX_SHOWN_TRACKED + MAX_QUEUE` (84) ids are remembered.
- The text sent is already cleaned and cut; Rust's `sanitize` leaves it
  unchanged (checked for every fixture on both sides).

The app side (phone build only, `app/src/phone/.../org/openplay/app/notices`):

- `NoticeListenerService`, a `NotificationListenerService`, hands every
  notification to `NoticeRelay`. `readNotification` checks the app against the
  allow list from the package name alone, before any extra or label is read;
  while no computer is attached nothing is read at all. Title is
  `EXTRA_TITLE`, text is `EXTRA_BIG_TEXT` or else `EXTRA_TEXT`.
- `NoticeRelay` keeps the allow list and, per session, a fresh `NoticeSource`
  (granted on `attach`, revoked on `detach`), and passes what it sends to a
  `NoticeTransport`. `attachChannel` puts one over the `notices` data channel
  (during a share, after the computer's grant); `InMemoryNoticeTransport` is for
  tests and the debug build.
- `NoticeSettingsActivity` ("Notice Sync", a button on the phone's waiting page): notification access
  on or off, a button to the system page (`ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS`
  on API 30+), and one switch per app, all off: the launcher's apps, apps with
  a notification showing, and apps already allowed. The list is saved in
  app-private `SharedPreferences` and restored under `AppAllowList`'s rules (an
  invalid entry is skipped, at most 200).
- The board build has none of it: `core-notices` is a `phoneImplementation`
  dependency, and `verifyBoard*NoCapture` fails on `org.openplay.app.notices`,
  `org.openplay.core.notices` or `NotificationListenerService` in the board dex.
- Debug build only, `NoticeDebugReceiver` (needs `DUMP`, which `adb shell`
  has) attaches an in-memory transport and logs counts, never text. Run on the
  emulator in `docs/evidence/android-notices/`.

Never tried on a real phone.

## Touch control (core-input)

The Rust side is `crates/abilities/openplay-abilities/src/input`, wired in the
receiver's `net/input.rs`. This module produces
`OutboundInput` objects for an `InputSink`; `InputChannel` writes them, and
heartbeats, on the `input` data channel in the bytes pinned by
`fixtures/input/wire.json` (see "Touch control, Camera Link, Notice Sync and Pick Up
from the phone"). The event notation in the other `fixtures/input/` files is a test
notation. `fixtures/input/` also pins the limits and `SenderInput`;
`InputFixturesTest` replays them, and a Rust test
(`the_host_plays_every_release_the_sender_gives`) shows the host plays every
release `SenderInput` gives.

Trackpad mode only (#199 step 1), with the existing events:

- One finger moves the pointer; a tap is a left click; a finger held still for
  500 ms presses the left button and dragging drags; two fingers scroll. A
  third finger, and a touch that starts on the letterbox bars, are ignored; a
  drag out of the picture is held at the edge; a layout change ends the
  gesture with a release (design note, 8.2 and 8.3).
- Motion and scroll go out at most once per 17 ms (about 60 a second), cut per
  axis to the host's clamps (500 motion, 100 scroll).
- The phone keeps under half the host's per-window budget for each class, so
  a stuck loop cannot make the host end the session; a release of something
  sent as down always goes, the release of a press not sent never does.
- Stop and revoke send the release of everything sent as down. Losing the link
  releases locally and sends nothing; the computer releases by itself after
  2 s with no input. A button held with nothing sent for 2 s is released by the
  computer's watchdog, so the phone ends that drag too. A new grant is needed
  after any of these, and nothing held carries over.

Not built: `PointerAbsolute` and the 0..=65535 mapping of design note 7.7 (needs
a threat model update). Undecided: the code every time for Input (an open
decision in `input/mod.rs`).

## Camera Link (core-camera)

Issue #191. The Rust side is the computer's (`camera_link/`, wired in the
receiver's `net/camera.rs`).
`CameraShare` produces and judges objects; `CameraChannel` carries them on the
`camera` data channel in the bytes pinned by `fixtures/camera/wire.json` (see
"Touch control, Camera Link, Notice Sync and Pick Up from the phone").
`fixtures/camera/` (written by `cargo test -p openplay-abilities --test camera_fixtures`)
pins the parameter rules, the queue and watchdog, and scripted runs of the
real `CameraLink`; `CameraFixturesTest` replays every step, comparing the
result, the state, the indicator, the grants, the open prompt, the device and
the queue counters.

- `StreamParams.of`: H.264 only (ASCII case-insensitive), 160..3840 x 120..2160,
  even sizes, 1..60 fps, 100..50000 kbit/s. Refused, never clamped.
- `FrameQueue`: 8 frames (`QUEUE_FRAMES`), the oldest dropped and counted.
- `Watchdog`: frames of 1 byte to 4 MiB, at most `2 * fps` in a fixed
  one-second window, 3 s without an accepted frame is a stall, 30 refused in a
  row is misbehaviour.
- `CameraLink`: the computer's session, rule for rule (one owner, `busy` for a
  second phone, a fresh Allow every session, no timeout that accepts, only the
  owner's Stop counts). The phone does not run it; `CameraShareTest` feeds the
  phone's end into it in one JVM.
- `CameraShare`, the phone's end: `request(params)`, then `onAnswer`, then
  `start` opens the `CameraCapture`; encoded frames go through the computer's
  own `Watchdog`, after a pacer that keeps its rate window, so nothing the
  computer would refuse is queued. A camera running fast only loses frames
  (`droppedTooFast`); a run of empty or oversized frames ends the share. Every
  way out (Stop on either side, revoked, session gone, stall, camera failure)
  closes the camera and drops the queue. `isCameraOn` is true whenever the
  share streams or the camera is open.

The `CameraCapture` (Camera2 and MediaCodec) and the screen are in the phone app.
Not built: a foreground service for the camera and its notification.
`DevicePath`/`DevicePolicy` stay in Rust; they are the computer's.

## Drawing (core-drawing)

Drawing on the desktop receiver never leaves the screen: strokes are in memory,
go when cleared or when their sender leaves, and are never sent to a sender or
saved. So there is **no wire format** to mirror, and this module pins rules, not
bytes. `fixtures/drawing/` is written by
`crates/apps/openplay-receiver/src/window/annotate/fixtures.rs`:
`board.json` (scripted runs of `Board`, with the whole state after each step),
`tidy.json` (strokes and the shape each becomes, or none) and `mapping.json`
(`picture_rect` and `normalise`). `DrawingFixturesTest` replays them; the
ported Rust unit tests are `BoardTest`, `TidyTest` and `MappingAndPresenterTest`.

- Placement and mapping compare exactly. Points that went through `hypot`,
  `sin` or `cos` compare within 1e-4 of the picture (1e-2 px for `Tidy`),
  because Rust's libm and the JVM may differ in the last bit; which shape, how
  many points and their order must be equal.
- Turning the phone or the board needs nothing extra: strokes are kept in 0..1
  across the picture, so a new view size and a new `Mapping.pictureRect` keep
  them on the same spot. The desktop has no picture rotation, so neither has
  this module. There is no rate limit in Rust either; the limits are
  `MAX_STROKES` 500, `MAX_POINTS` 2000 and `MIN_STEP` 1 pixel, oldest first.
- Who may draw: only the person at the board. `Presenter.toggleDrawing` does
  nothing without a sender; `Presenter.inkPosition` drops a touch while two
  fingers are down; while drawing, a touch on a tile is ink and never presses a
  button (the view's job).
- Not built: the `Canvas` view that paints `Board.ink`, touch input
  (`MotionEvent` to `Board.pointer`) and the pen bar. The app does not depend on this
  module yet.

## Reach (core-reach)

EXPERIMENTAL, like Reach on the computer (`docs/relay-design.md`). **Tested in one
computer only, never between two networks, never on a phone.**

In the app:

- **Receiving** (phone build only; the board has no button and no page for it, and
  its build check refuses one): "Reach (EXPERIMENTAL): receive over the internet" on
  the waiting page opens `ReachActivity`: the notice, the relay, an optional STUN
  server and a switch that is off at every app start (nothing is saved). While on,
  the waiting page shows the one-shot ID and its countdown, and "Turn Reach off".
  The prompt says that the request came through a relay and has no "Remember this
  device". Reach is on only while the receiving page is shown: leaving it (another
  app or page, the screen off; not a rotation) turns it off. A relayed cast already
  on screen carries on. Questions for a relayed sender (files, clipboard, a link)
  say that the cast comes over the internet.
- **Turning it off** ends the parked place and withdraws a relayed prompt or code.
  A relayed cast already let in carries on, as on the computer; every other relayed
  connection is closed, at once or after its refusal has gone out. Losing the relay
  ends the ID.
- **Sending** (phone build): "Reach ID..." on "Share screen" takes the ID, the
  relay and an optional STUN server, for one cast. No reconnect, the code is typed
  every time, and the ID is not put in an Intent.
- **STUN** is used only for a relayed session and only the server the user typed
  (`stun://host:port`, handed to libwebrtc as `stun:host:port`). Every other cast
  has no ICE server, pinned by a test. No relay or STUN address is built in. If no
  direct way is found (30 s on the sender, 40 s on the receiver), the cast ends
  with the computer's wording that points to a VPN.

The rules `core-reach` keeps:

- **Only from an ID the user typed.** `ReachTarget.typed(relay, id)` checks both
  before anything goes on the network, with Rust's texts for the user. Nothing from
  the network makes a target.
- **Unpinned.** The pipe leads to whoever holds the ID; the relay is not trusted.
  The inner TLS is unpinned and the code exchange, bound to the certificate seen,
  is what authenticates the receiver. The relay's own TLS (`wss://`) is checked
  against the system's trusted certificates and the name, which only protects the
  ID on its way.
- **Allow and the code every time; nothing remembered.** The sender's
  `SessionRequest` says `paired: false` and no secret is saved; the receiver must
  never let a relayed sender skip the code, and must never offer to remember it
  (`gate.rs`: `via_relay`). The Kotlin `Gate` keeps these rules: see below.
- **No reconnect.** An ID works once at the relay; `ReachTarget.connect` throws
  `ReachError.USED` on a second call without touching the network.
- **Signaling only.** The relay carries the inner signaling connection, never
  video. An ID is never logged: `ReachId.toString()` shows two characters.

Shared vectors: `ReachFixturesTest` replays `fixtures/reach/ids.json`,
`messages.json` and `addresses.json` (written by
`crates/net/openplay-reach/src/id/fixtures.rs`). `RelayAddress` reads a strict
subset of what Rust's `url` crate accepts; the one fixture it refuses and Rust
accepts is named in the test (`wss:///path`).

**The receiver's side.** `ReachPlace` is reach.rs's `Place`: it parks, shows the
ID (`ReachView`, whose `toString` hides it), and hands the sender's `RelayPipe`
(a `core-net` `FedStream`) to `SignalingServer.feed`, Rust's `StreamFeed`. A fed
connection gets the same TLS, limits and timers as a TCP one, at most
`maxFedConnections` (8) at once, and an address of its own in 100::/64 (a TCP
peer in that block is refused), so two relayed senders never share one; its
events say `viaFeed`, which `ReceiverSession` passes to `Gate.onMessage` as
`viaRelay` (a required argument, as in Rust). For such a sender the `Gate`:

- asks for Allow and then the code every time: a remembered secret is never
  used and nothing is remembered, whatever the sender or the screen says;
- marks the prompt and the code page (`GateStatus.*.viaRelay`), with the texts
  in `ReachText` (Rust's `VIA_RELAY` and `CODE_VIA_RELAY`, word for word);
- starts no cool-down when it refuses one: its address never comes back.
  Instead `ReachPlace` waits before the next ID, 10 s doubling to 2 min after
  each refusal or fault, 2 s after a sender let in (`ReachBackoff`,
  `ReachTiming`); only relayed senders on screen count as let in;
- refuses a relayed request while Reach is off (`setReach`, off at every start),
  and turning Reach off takes away a relayed prompt or code (`denied`), leaving
  a sender from this network and every sender on screen alone.

These are pinned by `fixtures/reach/gate.json` (scripts run on the real Rust
session loop, replayed by `ReachGateFixturesTest`) and `fixtures/reach/backoff.json`
(`ReachBackoffFixturesTest`), both written by the Rust receiver's tests.

**TLS over the pipe.** Android's TLS (Conscrypt, at least on API 27) cannot be
laid over a `Socket` that is only a pair of streams, although the JDK's can. So
both ends put a loopback socket between the pipe and TLS (`core-net`'s
`bridge`): it listens for one connection, takes it only from the bridge's own
other end, and copies ciphertext.

Interop (`scripts/android-reach-interop`, loopback, one Mac): the real Rust relay
binary runs. A Kotlin receiver is the app's own `ReachReceiver`; Rust
`reach_probe` senders use its IDs, and their pipes are fed to `core-net`'s
`SignalingServer` in front of the real `Gate` with the real pairing library (JNI):
the prompt says "relay", Allow with Remember ticked gives a code and remembers
nothing, Deny refuses, addresses differ, the wait for the next ID doubles, and
turning Reach off or killing the relay takes a prompt away. A Rust receiver (the
real `SignalingServer`, fed the pipe) parks and the app's `ShareSender` reaches
it and remembers nothing.

On an Android 8.1 (API 27) emulator on 30 December 2026: `ReachPipeTest`
(`app/src/androidTestPhone`) ran TLS and signaling over a pipe in both roles, and
libwebrtc took the `stun:host:port` form. By hand, with the real relay and
`reach_probe` on the same Mac through `adb reverse`, the app showed an ID, the
relay prompt, and lost the ID when the relay was killed; a Rust sender got the
pairing challenge; and the app's "Reach ID..." reached a Rust receiver, which
answered busy. **Not run:** a code typed to the end over a relay on Android, any
picture or sound over Reach, a real STUN server, a real network, a phone, API 26.

## The receiver in the app

`android/app/src/main/kotlin/org/openplay/app/receive/`, used by both flavours:

- `ReceiverController`: one per process, started by the activity and stopped
  when it finishes (no foreground service: the board may not have one). In
  order: `Pairing.load` from `applicationInfo.nativeLibraryDir` (the APK is
  packed with `useLegacyPackaging` so the `.so` is a file there),
  `ReceiverIdentity` in `filesDir/openplay`, `SignalingServer` on 7290 (another
  port if taken), the `Gate` with `JniPairingEngine` and `PairedSendersFile`
  (`paired-senders.json` in the same folder), `ReceiverSession`, then mDNS with
  that fingerprint and port. A phone shows one sender (`maxScreens` 1).
- `NsdReceiverAdvertiser`: `_openplay._tcp` with the TXT record of
  `core-net`'s `ReceiverTxt`, pinned to the Rust receiver's by
  `fixtures/discovery/txt_record.json`; holds a Wi-Fi multicast lock while
  registered. A failed registration is logged and the receiver carries on.
- Every question's buttons are off for 800 ms after it appears, and again when
  the app comes back to the front with it still up (`core-net`'s `QuestionSlot`
  and `ArmedKey`).
- `RequestAlerts`: while a request waits for Allow and another page of the app is
  on screen, a box over that page names the sender, with "Show request" (opens the
  receiving activity, closing the pages above it) and "Deny", never Allow. A
  phone that is sharing its own screen is not busy to the gate, so it is asked
  too. With no page of the app on screen nothing is announced.
- `ReceiverScreen`: waiting page (name, addresses, short fingerprint, "Forget
  remembered devices", which asks once more before it forgets), the prompt (the sender's name, "The name is chosen by
  the sender", "Remember this device" unticked each time, Allow and Deny off for
  800 ms by `core-net`'s `QuestionSlot`, a port of `window/question.rs`), the code
  page (Cancel always works, as on the desktop) and the cast. The display name
  is the device name, else the model, if it passes `checkName`. The waiting page
  also gives the screen's size and the Second Screen size to pick on the computer
  for it (#189). The receiver sends its screen size in `SessionAccept`
  (`negotiated.screen`).
- The cast (#188): `ReceiverSession` answers pings itself and hands SDP and ICE
  of a sender let in to `CastSessions`, which makes one `core-media`
  `ReceiverMedia` per sender when the gate lets it in, and one libwebrtc
  `MediaEngine` while any cast exists. The answer and the receiver's candidates
  go back through the server. Frames go to a `SurfaceViewRenderer`, full screen,
  system bars hidden, centred at the video's own aspect ratio (letterboxed, never
  cropped or stretched), with a bar holding the status ("Connecting to …",
  "Casting from …", "Connection interrupted, waiting for …") and End; the bar goes
  away after 5 seconds unless files, the clipboard or links have buttons on screen, and
  a tap on the video shows or hides it. Turning the device does not restart the cast
  (the activity handles the configuration change). Sound plays through
  libwebrtc's audio module, with audio focus held while a cast is up; nothing
  records. Every way out frees the media, then the view, then the engine: the
  sender's `session_end`, End, the connection closing, libwebrtc reporting the
  connection failed, or the path staying interrupted for 10 s. While a cast is
  up the app logs once a second `cast stats fps=… decode_ms=… kbps=… frames=…
  dropped=… lost=… size=… decoder=…` (numbers only).
- Backups and device-to-device transfer exclude every file
  (`res/xml/data_extraction_rules.xml`), so the key and remembered secrets stay
  on the device.

The two Rust libraries the app loads (`libopenplay_crypto_jni.so` for pairing,
`libopenplay_airplay_rx_jni.so` for "Receive from Apple devices") are build output, not
in git (`android/.gitignore`). `scripts/android-jni-build` puts them in
`android/app/src/main/jniLibs/<abi>/`; run it before an APK that should pair, else the
app says the library is missing. `android-app.yml` runs it before assembling, so its
APKs can pair.

## Share screen (core-sender and the phone app)

The phone shares its screen, and optionally its sound, to a computer running
`openplay-receiver` (#190, #192). Phone build only: `src/phone/.../share/`, the
`mediaProjection` foreground service and its permissions are in the phone
manifest, and `verifyBoard*NoCapture` refuses `org/openplay/app/share/`,
`org/openplay/core/sender/`, any foreground service and `RECORD_AUDIO` in a
board build.

- **Who to share to.** "Share screen" (from the main page) lists receivers found
  with `NsdManager` (multicast lock held while browsing; entries without an
  address or a valid `fp` are dropped, names cleaned, at most 64), or takes an
  address. A typed address connects unpinned and the page says the code is the
  check; nothing from the network can make a `Manual` target.
- **Handshake.** `core-sender`'s `ShareSender`: Allow is pressed on the
  computer, then the code shown there is typed on the phone, then the
  receiver's proof is checked; only then is the screen captured (Android's
  dialog comes first, when Share is pressed). Every share asks
  for the code: remembered receivers wait for an Android Keystore store
  (design note, decision 7). A lost session reconnects (up to 3 times) only through a new
  Allow, on the same capture.
- **Capture.** Android's own dialog every time (`createScreenCaptureIntent`, the
  result used once and never stored), then libwebrtc's `ScreenCapturerAndroid`
  in the foreground service, scaled to at most 1280 on the long side, 30 fps.
  The notification names the receiver and has Stop; Stop on the page, Stop in
  the notification, the projection ending (revoked, or ended by the system),
  "Stop after N min" and a refusal each end the share and send `session_end`.
- **Encoder.** `ShareEncoderFactory`: H.264 Constrained Baseline 3.1,
  packetization-mode 1, only. libwebrtc's hardware factory first; otherwise the
  platform's `MediaCodec` H.264 encoder through `MediaCodecH264Encoder` (I420 or
  NV12 in byte buffers, as the codec lists; bitrate from libwebrtc's congestion
  control through `PARAMETER_KEY_VIDEO_BITRATE`; key frames on request and every
  2 s with SPS/PPS in front). That is the emulator's path
  (`c2.android.avc.encoder`).
- **Sound** ("Share phone sound", off by default, Android 10+). libwebrtc's own
  recording is switched off (`setAudioRecordEnabled(false)`), so it never opens
  the microphone; `PlaybackAudio` fills its buffers from an `AudioRecord` built
  with an `AudioPlaybackCaptureConfiguration` on the share's projection (media,
  game and unknown usages). Android asks for `RECORD_AUDIO` for that, and only
  when the switch is on. Apps that opt out of capture, and calls, are silent,
  and the page says so. Opus is offered only with the switch on.
- **Offer.** `SenderPeer`: the offerer, codec preferences H.264 (+ rtx) and Opus,
  offer checked under 16 KiB, trickle ICE both ways, no STUN or TURN.

Tests: `./gradlew :core-sender:test` (handshake states with a fake pairing that
keeps the JNI handle rules, the pin against core-net's Kotlin server, targets,
names, the fingerprint fixture); `scripts/android-share-interop` runs the
Kotlin sender against the **real Rust receiver** (`receiver_probe`, below) over
loopback: pinned, by address, wrong pin (no prompt), Decline, wrong code,
remembered. The emulator cast is in `docs/evidence/android-share/`.

`crates/apps/openplay-receiver/examples/receiver_probe.rs` is
`openplay_receiver::start` with no window, pressing Allow and handing the code
to the test through a 0600 file; it logs decoded frames and can save one.

## Touch control, Camera Link, Notice Sync and Pick Up from the phone

During a share, the phone can ask the computer for four abilities (#199,
#191, #198, #197). Phone build only; all ride on the share's own session and
peer connection, and nothing happens without a share.

- **Asking.** `core-sender`'s `AbilityClient`: after `SessionAccept` the phone
  sends the v3 `ability` request only when the person chooses it, and opens
  that ability's data channel (`input`, `camera`, `notices`, `link`) only after
  the computer's `grant`. A grant that was not asked for opens nothing; a deny, the
  computer's stop, the phone's stop, the channel closing and the share ending
  each close it; there is no timeout that turns waiting into a yes. A request
  from the computer is answered `unsupported`. The offer carries the base
  channel `openplay` only when the receiver said `data_channels`.
  `ShareDataChannel` (share package) is core-links' `DataChannel` over
  libwebrtc's, with the computer's 1 MiB send limit; `ShareAbilities` drives
  everything on one thread with a 16 ms timer.
- **Control the computer.** A touchpad (one finger moves, a tap clicks, hold to
  drag, two fingers scroll, as `TouchTrackpad`) and a keyboard field (US layout,
  `TypedKeys`; no suggestions, `IME_FLAG_NO_PERSONALIZED_LEARNING`), sent by
  core-input's `TouchControl` and `InputChannel` with heartbeats. Every exit
  sends the releases and a release-all; leaving the page stops control.
  `TouchControl.onKey` is the one new hook in core-input.
- **Use as webcam.** `CameraEncoder`: Camera2 straight into the platform's
  MediaCodec H.264 encoder (Constrained Baseline where known, else Baseline;
  Annex B with SPS/PPS before each key frame, key frame every second),
  1280x720 or the nearest size the camera offers, 30 fps, sent by core-camera's
  `CameraChannel` in 16383-byte pieces. The CAMERA permission is asked only when
  Start is tapped; the camera opens only after the computer answers `started`;
  the camera can be picked before and while it streams (one size they all have;
  only one is ever open); a red bar shows while it is open, with Stop; leaving the page stops it. The
  board build has no camera: `verifyBoard*NoCapture` refuses camera2, Camera,
  `org/openplay/app/webcam/` and `org/openplay/core/camera/`, and
  `board-r8.pro` removes libwebrtc's `Camera1*`/`Camera2*` capturers.
- **Send notifications.** A switch on the share page. `NoticeRelay.attachChannel`
  puts `NoticeChannel` under the listener; only apps on the phone's own allow
  list (empty by default) are read. A private notification is sent only as
  `Notification.publicVersion`, a secret one never; the person's lock-screen
  setting for the channel can only make that stricter. Removed notifications
  are withdrawn.
- **Pick Up.** A "Pick Up" button on the share page; pressing it is this
  phone's yes, and the computer asks "Send web links to and from this device?".
  `core-sender`'s `PickUpShare` is the port of the desktop sender's
  `casting/openplay/link.rs` (on only once the channel is open, ended if it is
  not open after 15 s): "Send link" for a typed or pasted link, and a link
  from the computer waits, above everything else on the page, for Dismiss or
  Open (buttons off for 800 ms; on a relayed share it says that the cast
  comes over the internet). Three dismissed in a row end it; asking again takes
  a new press and a new Allow on the computer. A link waits until the share page
  is looked at: there is no notification, and the other share pages do not show
  it. It is held in memory only. Tested against a scripted computer in one JVM
  (`PickUpShareTest`); never run on an emulator or a device, and never with the
  desktop receiver.

Proof on the emulator against the real Rust receiver:
`docs/evidence/android-phone-abilities/` (`receiver_probe` built with
`--features probe`, which puts fakes in place of the input portal,
v4l2loopback and D-Bus behind the receiver's real hubs). With one tablet (Lenovo
TB-X304L, Android 8.1) and real computers (`CHANGELOG.md`): the webcam was tried on
GNOME, and touch control briefly on GNOME and on one Mac, where on 29 December 2026
swipes moved the pointer and a tap, a key, a drag and a scroll were not tried. Notice
Sync has never run with a real device.

## Quick Send, Shared Clipboard and Pick Up in the app (#195-#197)

`android/app/src/main/kotlin/org/openplay/app/receive/links/`, both flavours. The phone or
board is the receiver of a computer's cast; the Rust originals are the receiver's
`net/files.rs` and `net/clipboard.rs`.

- The gate now says `data_channels: true` and hands ability messages of an
  admitted sender to `LinksHub` (`GateConfig.dataChannels`, `Gate(onAbility = …)`;
  without a handler a request is still `unsupported`, and a stranger gets nothing).
  The hub runs on its own thread with core-abilities' `Abilities` and one prompt.
- **One question at a time.** The screen shows the gate's Allow or code page
  first, then an ability question ("… wants to send you files / share your
  clipboard / open links here"), then a transfer's Accept page, then a link's
  Open page, never two at once; the cast steps aside while one is up. Every
  button is off for 800 ms after its page appears. Grants are for the cast only
  (the wire has no "always"); a no, or Stop pressed here, stands for the cast; a
  question taken back three times is not asked again. Grants are keyed by the
  connection, not the id the sender states.
- **Data channels** (core-media `WebRtcDataChannel`, core-links' `DataChannel` over
  libwebrtc): the sender's base channel `openplay` is kept; `files`, `clipboard`
  and `link` only while that grant stands (`LinksHub.accepts`, read when the
  channel opens), checked again on the links thread, one per label, valid labels
  only. Stop, the sender's stop and the session's end close them. Rust's limits:
  16 KiB a message (a bigger one closes the channel), 1 MiB of unread messages,
  and `send` is busy past 1 MiB waiting to go out.
- **Quick Send**: the offer shows the sanitised names (8, then "and N more") with
  Accept and Decline; progress with Cancel; files arrive as `.openplay-…part`
  (0600) in a folder of their own under `noBackupFilesDir/quick-send` and get
  their names only once size and SHA-256 match. `StagingSink` is core-links'
  `DirectorySink` with one change: install is a rename to a free name, because
  an app may not make hard links in its own data on Android (the emulator
  refused `DirectorySink`'s with "disk"). Then the verified files are copied out,
  never over a file: to `Download/OpenPlay` through MediaStore on API 29+, to the
  app's folder (`Android/data/<package>/files/Download`) on 26–28, with no
  storage permission. Nothing is opened. Half files of a run that was killed are
  removed at the next start, and files verified but not copied out are copied then.
- **Shared Clipboard**, on demand: text from the computer goes on the clipboard
  marked `EXTRA_IS_SENSITIVE` (API 33+, so the system shows no preview). "Send
  clipboard" reads the clipboard on the press only: Android 10 and later let an
  app read it only while it is on screen, and the question page says so. A copy
  marked sensitive is refused (`SourceHints.concealed`), as is anything over
  64 KiB, not plain text, or with control characters; 5 items per 10 s.
  Rust's 60 s "waited too long" rule is not needed: text is written as it comes.
- **Pick Up**: links cross a `link` channel that the computer opens after the
  phone's Allow, one link per message as UTF-8 text, both ways, as between the
  desktop apps (`docs/protocols.md`), with which this app has never been tried.
  Each link that arrives goes through core-links' `LinkPipe` and `LinkPrompt` (a
  hostile one is refused before any prompt) and is shown with the host on a line
  of its own, the link (cut in the middle past 160 characters; Open opens the
  whole one), the warnings, the host once more in one line right above the
  buttons, Open and Dismiss; three dismissed in a row stop Pick Up for the
  cast, and an Open starts the count again. Open starts an `ACTION_VIEW` Intent;
  nothing opens by itself. The phone build also has a "Send link" box for each
  computer Pick Up is on with: a link is typed or pasted by the person, checked
  with the same `validateLink` (so it sends only what this port accepts, in its
  normalised form), and goes only on the press. The app never reads the clipboard
  for it, and the phone is never told whether the link was opened. **The board
  build receives links and has no Send box.**
- The buttons that grant or send (Allow on every question, the AirPlay page's
  included, Accept, Open, "Send link", "Send clipboard") drop a tap that comes
  through another app's window drawn over them (`filterTouchesWhenObscured`; a
  window over another part of the screen is not noticed).
- Logs carry counts, steps and exception classes only: never clipboard text, a
  file name, a link, or a message's content.
- Android keeps a picture of an app for the recents list. On Android 13 and
  newer it is turned off while a link question is up or a "Send link" box holds
  text, and stays off once captions were on. **Below Android 13 an app cannot
  turn it off, so that stored picture can hold the link.**

Tested: `LinksHubTest`, `ReceivedFilesTest`, `StagingSinkTest` (JVM), and on the
emulator with the real Rust sender (`docs/evidence/android-links/`). Between a Mac and
one tablet, on 29 December 2026 (`CHANGELOG.md`): Shared Clipboard text went to the Mac,
and a file was offered to the tablet; no record says that a file arrived.

## Live captions

Issue #194; design in [`live-captions-design.md`](live-captions-design.md),
"Android (#194)". **Built, never run with a speech recogniser.** Both flavours.

- A "Turn captions on" button in the cast's top bar. Off at every start and for every
  new cast; nothing is remembered. While on, a band over the picture says
  "Captions on: automatic captions by this device's speech recognition, may be
  wrong" above at most two lines.
  While a question covers the picture they pause, and come back with it.
  Leaving the screen turns them off. A cast that came through Reach (phone
  build) is captioned like any other; its sound is recognised on this device
  and its questions, which say it comes over the internet, pause captions too.
- The sound is the cast's, tapped from libwebrtc's decoded track
  (`ReceiverMedia.setAudioSink`) on its way to the speaker: copied into a 10 s
  queue that drops the oldest, so playback never waits.
- Only `createOnDeviceSpeechRecognizer`, fed through `EXTRA_AUDIO_SOURCE`. The
  button is greyed out, with the reason under it, when the cast has no sound,
  before **Android 13**, without on-device recognition, or while OpenPlay holds
  `RECORD_AUDIO`.
- **Captions ask for no permission.** A recogniser that does not take the fed
  sound may open the microphone instead; without `RECORD_AUDIO` Android should
  refuse that for this app. The board build never declares it. The phone build
  does, for "Share phone sound" (#192): once that was granted, captions stay off
  until it is taken away in Android's settings.
- **Not known** (needs a device with Android 13 or newer): whether a
  recogniser service accepts the fed sound without `RECORD_AUDIO` (if it asks
  for it, captions turn off saying so; asking for the permission is an owner
  decision, not taken), whether it takes `EXTRA_AUDIO_SOURCE` at all, which
  language it uses (the request names none), its delay, speed and battery use,
  and whether it takes audio focus or makes sounds.
- Text and sound are not logged, stored, sent or put in saved state by OpenPlay,
  and the recents picture of the app is turned off once captions were on. An
  accessibility service or assistant the person has enabled can read the words
  on screen.
  What the device's own recognition service does with them is not OpenPlay's to
  say.

Tested: `core-captions` and `CaptionsAdapterTest` on a JVM; the sound tap on an
API 27 emulator (`LoopbackTest.testSoundSinkIsFedOnlyWhileSet`), where a cast
with sound from the Rust sender example also showed the button greyed out with
"Captions need Android 13 or newer". Never run: any recogniser, the band on a
screen, real speech, a real phone.

## About OpenPlay

"About OpenPlay", the last button on the main screen of both flavours, is a page
that explains what OpenPlay is, how a cast starts, the ways to connect, what
this build can do, what OpenPlay runs on, and the safety rules. Its words are in
one object, `app/src/main/.../about/AboutText.kt`; the board's page never says
it shares its screen (`AboutTextTest`). **Change it when a feature or its status
changes**: nothing else checks it against what the app does.

## What is missing

What has been seen working, and on what, is the table in
[`android/README.md`](../android/README.md#what-works-and-how-it-was-seen). Still open:

- **Reach tried for real (#200).** No cast has crossed two networks, no picture or
  sound has gone over a relayed session on Android, and no phone has run it.
- **The cast (#188, #189).** The evidence kept in the repo is from the emulator, from a
  Rust sender on the same laptop through `adb forward` (`docs/evidence/android-video/`).
  The hand runs to one tablet kept no log or photo and no delay was measured. Not done: a run
  on a phone, a kept log and photo, hardware `MediaCodec` numbers, a note on the sound,
  and reconnecting after a lost connection (a reconnect asks Allow again, as on the
  computer).
- **Share (#190, #192).** The evidence kept in the repo is from the emulator, to a Rust
  receiver on the laptop through a typed address. By hand on 25 December 2026 one tablet
  shared its screen to a Linux laptop for about 23 minutes, and to a Mac (#190: no photo,
  and the ways of ending capture were not each noted). Sound was reported working by hand
  on 28 December 2026 (#192: no log, the device not named, and
  whether it was in sync not noted; `CHANGELOG.md` has sound on an emulator only). Not done: a phone, and remembered receivers (every share asks for
  the code).
- **Quick Send, Shared Clipboard and Pick Up (#195-#197).** Not done: a 1 GB folder both
  ways, the phone as the sender of files or clipboard text during a share, a password
  manager's copy on a real phone, and Pick Up with the desktop apps. **Sending a link
  from the phone has run only in unit tests**: not on an emulator, not on a device, not
  against the Rust apps (the interop scripts have no data channels).
- **Quick Send with no cast.** The app refuses a files-only request before any prompt
  (`Gate.kt`).
- **mDNS seen from a computer.** `NsdReceiverAdvertiser` registers (the log says so on
  the emulator, whose NAT carries no multicast). No record in the repository shows a
  Linux `openplay list` finding an Android device: issue #186's "done when" is not
  met yet.
- **Drawing over a received cast (#193).** Rules only, in `core-drawing`.
- **Lint cannot see an Android API that the pure modules use and Android lacks**
  (they are plain JVM jars to the app). `scripts/android-api-check`, run by
  `android-app.yml`, checks every `core-*` module's classes against the SDK's
  `api-versions.xml` at minSdk instead; it caught `Files.readString` and
  `Arrays.compareUnsigned`.
- On an x86_64 emulator (API 36), `core-net`'s in-memory PKCS12 key store works with
  Android's TLS provider, a pinned Rust client connects and a wrong pin is refused. The
  server ends connections by closing the raw TCP socket and never closes the `SSLSocket`
  on top (closing it can block); whether Conscrypt then frees its native TLS state
  promptly, or only at garbage collection, has to be checked on a device.
- Replaying `fixtures/crypto` on the JVM. The vectors use fixed randomness, and
  the JNI handles make their own code and nonces, so they cannot be fed through
  `Pairing`; they stay checked by `cargo test -p openplay-crypto-jni`.
- The pairing library for 32-bit ARM (`armeabi-v7a`) is in the APK but has not been
  tried on such a device.
