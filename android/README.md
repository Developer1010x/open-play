# OpenPlay for Android

The Android app (design: [`docs/android-receiver-design.md`](../docs/android-receiver-design.md);
issues #184 A1, #185 A2, #187 A4).

> **Status: only the plain-Kotlin core exists.** It is unit-tested on a desktop
> JVM. There is no app, no APK, and nothing has run on an Android device or
> against a real sender.

## What is here

| Module | What it holds |
|---|---|
| `core-protocol` | Pure Kotlin/JVM, no Android classes. Every `SignalingMessage` with a JSON codec that writes the same bytes as Rust, `validate()` with the same limits, `checkName`, and the receiver `Gate`: Allow, then the code or a remembered proof, one guess per Allow, `busy` for a second sender, cool-down, and the replies sent before Allow. |

The Rust originals: `crates/core/openplay-protocol/src/message.rs` (wire format and
limits) and `crates/apps/openplay-receiver/src/net/gate.rs` (the gate).

Pairing cryptography is not written in Kotlin. The gate calls it through
`PairingEngine`, which has the same shape as the JNI crate `openplay-crypto-jni`
(branch `feat/prajwall-apk-jni-crate`, its README lists the methods). The tests use
a fake engine that keeps the JNI's handle rules.

## Build and test

Needs Java 17. Nothing else: Gradle comes from the wrapper.

```sh
cd android
./gradlew :core-protocol:test
```

From the repository root, as CI runs it (`.github/workflows/android-core.yml`):

```sh
./android/gradlew -p android :core-protocol:test
```

The tests read the shared vectors from `../fixtures` directly; they are never
copied here. Point a run at another copy with
`-Popenplay.fixtures=/path/to/fixtures`.

What runs:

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

## Gate rules worth knowing before wiring the app

- `decide(connection, prompt, accept, remember)` takes the `PromptId` from the
  status that was drawn. Every prompt and every code has a new id, so a late tap
  never answers a different question, even if a connection id is reused.
- Call `onMessage`, `decide`, `connectionClosed` and `endSession` on one thread.
  Only `status` (`@Volatile`) may be read from another.
- Any failure after Allow ends in a refusal (close, cool-down, handle freed).
  Remembering a sender is best effort, as in Rust: if the store fails, the
  right code still gets in, and the sender is asked for the code next time.
- Not ported: the 800 ms arming delay on new questions (`window/question.rs`).
  That belongs to the app's UI.

## What is missing

- **The `app` module** (phone and board flavours, the manifest, the Allow and code
  screens, the TLS WebSocket server, mDNS, libwebrtc). It waits for the Android SDK,
  which is not installed on the build machines yet.
- `core-net`, `core-media` and `core-crypto` (the JNI binding and the `Pairing`
  class), from the design note's layout.
- A `PairingEngine` over the JNI library, and replaying `fixtures/crypto` through it.
- Ping/pong, SDP and ICE handling. The gate leaves them to the media layer, which
  takes them only for a connection where `Gate.isAdmitted` is true.
