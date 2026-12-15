# Android receiver with touch-back: design note

Status: **design only. No Android code exists in the repository** and the Android
app is paused. Written 15 December 2026. Nothing below has been built, run or
measured.

Grounding: `AGENTS.md`, `CLAUDE.md`, `docs/vnc-design.md` (style),
`docs/roadmap.md`, `docs/features-map.md`, `docs/protocols.md`, `docs/crypto.md`,
`docs/shared-input-threat-model.md`, `.claude/agents/android-parity.md`, and the
code cited inline. Anything not checked is marked UNKNOWN.

**Environment, stated plainly.** This session has JDK 25 (`openjdk 25.0.5.1`).
It has **no Android SDK, no NDK, no Gradle, no `adb`, no `kotlinc`, no
`cargo-ndk`** (`ANDROID_HOME` unset; `which` found none of them; `rustup` is not
on `PATH`). So no Android target was built, no AAR was fetched, and every claim
about Android APIs, library versions, sizes and store rules below is from memory
or unchecked. Slice 0 exists to replace those with measurements.

## 1. The ask, and questioning it

An APK that is an OpenPlay **receiver**: a phone, tablet or Android board shows a
cast, with a **touch** UI. Touch on that receiver can also be sent **back** to the
casting computer (Shared Input). The owner has decided that "also send touch back
to the sender" is wanted.

Premises to question:

1. **Two directions of trust.** For the cast, the phone is the *receiver* and shows
   Allow and the code (`crates/apps/openplay-receiver/src/net/gate.rs:137`,
   `:172`). For touch-back, the computer is the machine being *controlled*, so
   **the prompt belongs on the computer** ("One prompt per ability per session, on
   the device it affects", `docs/features-map.md:33-35`). The brief says the
   receiver app shows Allow and the code: true for the cast, **inverted for
   touch-back**. Section 7 follows the features-map rule and the owner should
   confirm (decision 4).
2. **Naming trap.** In `crates/abilities/openplay-abilities/src/input/` the
   "receiver" is the host that injects (`input/host.rs:1`, "the receiving side");
   the "sending half" is `SenderInput` (`input/sender.rs:1`). In a touch-back
   session the phone is the *input sender* and the casting computer is the *input
   host*, which is the opposite of cast roles. The threat model lists
   "receiver-to-sender input is out of scope" (`docs/shared-input-threat-model.md`,
   row 20), and read literally that is this feature. Row 20 means "input flowing
   the wrong way through one type", but the wording must be reconciled in the
   change that adds this.
3. **The existing input vocabulary has no touch.** `InputEvent` is `Key`,
   `PointerMotion {dx, dy}` (relative), `Button`, `Scroll`
   (`crates/abilities/openplay-abilities/src/platform/mod.rs:112-119`), and
   "relative motion only" is a deliberate control (threat model row 12). A touch
   board wants "touch the picture, the computer clicks there": absolute position.
   That is a new event kind, not a reuse. A **trackpad mode** (touch deltas become
   relative motion) needs no new event and dissolves the coordinate problem; it is
   a poor fit for a wall board. See section 8.
4. **Does the receiver need to be a new native stack at all?** `docs/browser-sender.md`
   shows `pairing.rs` compiling unmodified to wasm, and a browser *sender* is
   designed. A browser *receiver* page (WebRTC in Chrome on the phone) would dissolve
   most of this document, but it cannot advertise over mDNS or run a TLS server on a
   self-signed certificate that senders pin, so a phone browser cannot be the
   receiver the sender discovers. That is why a real app is needed. (Reverse:
   the phone could *open a page served by an OpenPlay PC receiver*; that is Present
   from a browser, not this.)
5. **Is it necessary to run in the background?** No. CLAUDE.md says the PC app's
   receiving "is off till the user starts it"; the same rule dissolves the
   foreground-service question for v1 (section 10).

## 2. Goals and non-goals

Goals (v1):
- Receive one OpenPlay cast (H.264 video, optional Opus) on Android, discovered by
  mDNS or by IP, behind the **same** Allow, then 6-digit code gate.
- Touch UI usable on a phone and a large board: fullscreen, big targets, rotation.
- Local drawing over the video (parity with `window/annotate.rs`), receiver-local.
- Later slices: touch-back as an `Input` ability, off by default, its own prompt.

Non-goals:
- Sending a cast from Android (MediaProjection). `docs/roadmap.md:100` says do the
  receiver first because it has no capture to write.
- AirPlay or Miracast receiving. Camera Link and Notice Sync (they need the app, but
  are separate abilities, `docs/features-map.md:171`, `:270`).
- Keyboard-back and key events (touch and scroll only in v1; keys are the most
  dangerous part, threat model rows 12 and 17).
- Multi-touch gestures to the computer in v1 (section 8).
- A relay or reach over the internet (`docs/reach.md`).
- Background or lock-screen receiving.
- Any change that weakens the gate: no remembered Allow, no timeout that accepts.

## 3. App architecture: options

Facts that decide it:
- The wire format is JSON (`message.rs:4-6`), easy in Kotlin.
- The **code exchange is not**: `CodeExchange` is SPAKE2 over `Ed25519Group` from
  the `spake2` crate with fixed identities (`crates/core/openplay-crypto/src/pairing.rs:70-71`),
  proofs are length-prefixed HMAC-SHA256 (`pairing.rs:181-188`), and the receiver
  proves back. A Kotlin port must match the crate's transcript byte for byte.
  Whether any JVM library does is UNKNOWN (not searched). `docs/browser-sender.md:62-75,81`
  already decided that rewriting SPAKE2 in another language "is not an option worth considering".
- `.claude/agents/android-parity.md` currently says the Android side "is built in
  Kotlin against the JSON wire format, not by sharing Rust code". **This note
  proposes amending that for the crypto only**: if Kotlin, hand-port SPAKE2 and
  accept the interop risk.
- The receiver's gate logic lives in the app crate with GStreamer types
  (`crates/apps/openplay-receiver/src/net/gate.rs`, `Pending`, `SharedFrame`), so it
  is not importable as is.

| | A. Kotlin + libwebrtc | B. Kotlin + GStreamer Android | C. Rust core via JNI, existing crates |
|---|---|---|---|
| Media | libwebrtc Android AAR, `MediaCodec` hardware H.264 via its decoder factory | GStreamer Android SDK (`webrtcbin`), same engine as the Linux receiver | `openplay-pipeline` on Android (GStreamer) |
| UI | Compose / Views (touch is native) | Compose, video into a `Surface` via `glimagesink`/`androidmedia` | eframe on Android (roadmap `docs/roadmap.md:97` says an entry point is needed) |
| Crypto/pairing | needs Rust JNI anyway (above) or a risky port | same | reused unmodified |
| Interop risk | SDP differences: libwebrtc offers/answers many codecs; sender validates SDP to 16 KiB (`message.rs:90`, `:136-138`) and expects H.264 | lowest SDP risk (same `webrtcbin` as the sender) | lowest |
| Licence | libwebrtc BSD-3 (from memory, not checked); fits GPL-3.0 | LGPL-2.1+ (from memory); fine for GPL-3.0 if shared libs, relinkable | GPL-3.0 own code plus GStreamer LGPL |
| Size | UNKNOWN. Typically tens of MB per ABI; measure | UNKNOWN. Plugin set drives it; typically larger than A | UNKNOWN, largest |
| Build/CI | Gradle + a Maven dependency; **needs a trusted AAR source** (Google stopped publishing its own, UNKNOWN current state) | GStreamer Android SDK download + NDK + cerbero-built or prebuilt, heavy | NDK + `cargo-ndk` + GStreamer SDK + Gradle, heaviest |
| Touch UI | best | good | weakest (egui touch on Android, never tried; `window/video.rs` handles `egui::Event::Touch`) |
| F-Droid | prebuilt AAR is a blob problem, UNKNOWN | build from source is huge | same |

### Choice: A + a small Rust JNI crate for the crypto (call it A+)

Kotlin app with libwebrtc for media and native UI, plus **one small Rust crate**
exposing only `pairing.rs` (SPAKE2, proofs, `random_hex`, `sender_id_for` not needed
for a receiver) and the certificate fingerprint through JNI. It follows the
`#[path]`-include precedent of the wasm spike (`docs/browser-sender.md:62-75`), so
nothing is rewritten and the same unit tests cover both.

Why the others lost:
- **B** gives the lowest SDP risk but the heaviest toolchain for a project that today
  has no Android build at all, and a GStreamer Android build is the part this team
  has never run. Keep B as the **fallback if slice 0 shows libwebrtc cannot answer the
  sender's offer** (decision 1).
- **C** drags GStreamer, egui-on-Android and `ring`/`aws-lc-sys` C builds into one
  step, each of which `CLAUDE.md` already flags as fragile; and the UI would be the
  least native on the platform whose point is touch.
- **Pure Kotlin** (no Rust): rejected on SPAKE2 grounds above, unless slice 0 finds a
  JVM implementation proven against the Rust crate with shared vectors.

Cost of A+: the gate state machine (Allow, code, remembered proof, cool-down, `Busy`)
exists a **second time**, in Kotlin. That is the main security cost. Mitigation: a
conformance suite of Rust-generated transcripts replayed against Kotlin (section 13).
The alternative, extracting a GStreamer-free `gate` into a shared crate and calling it
over JNI, is cleaner and larger; it is decision 2. Recommendation: **start with the
Kotlin gate + conformance vectors**, and extract only if the vectors keep drifting.

## 4. Discovery

The receiver only **advertises**. Android does not need to browse.

- Service type `_openplay._tcp` (`crates/net/openplay-discovery/src/lib.rs:37`,
  `SERVICE_TYPE` is `"_openplay._tcp.local."`). Register with `NsdManager.registerService`
  (API from memory; not verified here).
- TXT keys, from `TxtRecord::to_properties` (`crates/net/openplay-discovery/src/record.rs`):
  `v` (protocol version), `dn` (display name), `cap`, `vc`, `ac`, `res`
  (`WIDTHxHEIGHT`), `fps`, `fp` (certificate fingerprint), `port`. The brief says the
  fingerprint key is `fp`: confirmed.
- `fp` is the SHA-256 of the certificate, 64 hex digits, colons allowed
  (`is_valid_fingerprint`, `record.rs`). A sender requires **both an address and a
  valid `fp`** for a discovered receiver and never falls back to unpinned TLS
  (`CLAUDE.md`, "Receivers added by IP"; `docs/crypto.md` "TLS certificates"). If the
  Android app fails to register `fp`, a Linux sender must refuse it; that is the
  right failure and must not be "fixed" on the sender.
- Default port `DEFAULT_PORT = 7290` (`crates/core/openplay-common/src/lib.rs:25`);
  advertise the real port in `port`.
- Register the service **before** binding, as the Linux receiver does, because the
  fingerprint must describe the certificate about to be served (`docs/crypto.md`,
  "Ordering matters"). Order on Android: generate or load the certificate, compute
  `fp`, bind, then register.
- Do not trust or log TXT text from the network; the Android side advertises only,
  so the inbound text risk is on senders (they run `clean_text`, `record.rs`).
- UNKNOWN: whether `NsdManager` can set binary-safe TXT values of 64 chars, whether
  a multicast lock is needed to be *seen* (advertising generally is not; browsing is),
  and whether the OS's mDNS responder is reliable on Wi-Fi-isolated networks. Test in
  slice 1 on three devices.
- Possible Android local-network permission regime on newer releases: UNKNOWN,
  check the target SDK's rules at slice 1.

## 5. Signaling server and the gate (must not weaken)

Android runs a **TLS WebSocket server** (`wss://`) with a self-signed ECDSA P-256
certificate. The Rust equivalent is `SignalingServer` with
`CertificateManager::server_config()` (`crates/core/openplay-crypto/src/tls.rs:37`).

Server hardening to mirror (`crates/net/openplay-signaling/src/server.rs`):

| Rule | Value | Source |
|---|---|---|
| TLS handshake timeout | 10 s | `server.rs:26` |
| Must send a valid `SessionRequest` within | 15 s | `server.rs:56`, `:500-502` |
| Max connections, per IP | 16, 3 | `server.rs:47`, `:52` |
| Message rate | closes above 50 per second | `server.rs:61`, `:542` |
| Max message and frame size | 64 KiB | `crates/net/openplay-signaling/src/lib.rs:26` |
| Server pings | every 30 s; idle timeout 120 s | `server.rs:41`, `:32` |
| `validate()` before any state sees a message | all messages | `server.rs:552` |

**The gate, in order** (`gate.rs`), which the Kotlin gate must reproduce exactly:

1. `protocol_version != PROTOCOL_VERSION` gives `SessionReject{version_mismatch}`
   (`gate.rs:21`). Today `PROTOCOL_VERSION` is 2 (`crates/core/openplay-common/src/lib.rs:28`).
2. No `"h264"` in `video_codecs` gives `no_compatible_codecs` (`gate.rs:34`).
3. A request on a connection that already owns a session, or already has a prompt,
   is **ignored** and the first request's data stays (`gate.rs:42-53`).
4. A source IP in cool-down gets `busy` and the socket is closed. Cool-down is 10 s,
   doubling to 120 s, forgotten after 10 minutes, table capped at 64 (`gate.rs:57`,
   `:312-345`).
5. Screen full (`active.len() >= max_screens`) gives `busy` (`gate.rs:68`). **A phone
   should use 1** (deliberate deviation from the default 4, limit 5,
   `crates/core/openplay-common/src/config.rs:26,29` (MAX_SCREENS, DEFAULT_SCREENS); decision 6).
6. Any prompt already open gives `busy` (`gate.rs:87-97`): exclusive.
7. Show the prompt with the **sanitised sender name** (the name is the sender's and is
   security-relevant). **Wait for a human with no timeout.**
8. Allow, then: remembered (`paired` true **and** a stored secret) gives
   `AuthChallenge{nonce}`; otherwise `PairingChallenge{receiver_pub_ecdh}` and show a
   fresh 6-digit code (`gate.rs:155-186`). Remembered devices skip the code, **never
   Allow**.
9. One guess per Allow. A wrong or malformed answer gives `session_reject{wrong_code}`,
   closes, and starts cool-down (`gate.rs:191-226`, `:292`). A wrong remembered proof
   gives `not_paired` (`gate.rs:277`).
10. `SessionAccept` only after the proof verified, and `PairingConfirm` (or
    `AuthConfirm`) goes out before it (`gate.rs:225-228`, `:347`).
11. Do not replace a saved remembered entry with a sender-chosen id (`gate.rs:229-245`
    area).

The **receiver app shows Allow and the code**. The Android UI must make Allow a
physical tap that cannot be triggered by the video surface, a notification action, an
accessibility service or a deep link. The code is shown only after Allow, to the
person at the receiver, and is typed at the sender.

Secrets at rest: the Rust `PairedStore` writes plain JSON with mode 0600 (`docs/crypto.md`,
"Remembered devices"). On Android use app-private storage; wrapping with an Android
Keystore key is an improvement, decision 7.

## 6. Wire parity from PROTOCOL_VERSION 2

Everything is `#[serde(tag = "type", rename_all = "snake_case")]`
(`message.rs:4-6`): a JSON object with a `"type"` string and the fields flat beside
it. A unit variant is `{"type":"ice_complete"}`. Kotlin must **ignore unknown fields**
(serde does by default), treat a missing `Option` as null, and a missing `paired` as
`false` (`message.rs:14`). Limits are enforced by `validate()` (`message.rs:120-207`).

| `type` | Fields | Direction (Android is the receiver) | Limits |
|---|---|---|---|
| `session_request` | `sender_id`, `display_name`, `protocol_version`, `capabilities`, `paired` | in | names via `check_name`; codecs <= 16 of <= 32 chars |
| `session_accept` | `receiver_id`, `negotiated {video_codec, audio_codec?, max_bitrate_kbps, framerate}` | out | `receiver_id` via `check_name` |
| `session_reject` | `reason` | out | |
| `pairing_challenge` | `receiver_pub_ecdh` | out | <= 1024 bytes |
| `pairing_response` | `sender_pub_ecdh`, `pin_proof` | in | <= 1024 each |
| `pairing_confirm` | `confirm`, `receiver_cert_fingerprint` | out | <= 1024 each |
| `auth_challenge` | `nonce` | out | <= 1024 |
| `auth_response` | `nonce`, `proof` | in | <= 1024 each |
| `auth_confirm` | `proof` | out | <= 1024 |
| `sdp_offer` | `sdp` | in | <= 16384 bytes |
| `sdp_answer` | `sdp` | out | <= 16384 bytes |
| `ice_candidate` | `candidate`, `sdp_mid?`, `sdp_mline_index?` | both | starts `candidate:`, printable ASCII, <= 1024; index <= 8; mid <= 64 |
| `ice_complete` | none | both | |
| `bitrate_hint` | `target_kbps`, `reason` | out | |
| `ping` / `pong` | `timestamp_ms` / `timestamp_ms`, `receiver_timestamp_ms` | in / out | |
| `session_end` | `reason` | both | |

`capabilities` = `{video_codecs[], audio_codecs[], max_resolution?{width,height},
max_framerate?, supports_cursor}` (`message.rs:287-293`). Enums, snake_case:
- `RejectReason`: `busy`, `version_mismatch`, `no_compatible_codecs`, `not_paired`,
  `denied`, `wrong_code` (`message.rs:326-334`).
- `BitrateHintReason`: `packet_loss`, `high_rtt`, `recovery` (`:339`).
- `SessionEndReason`: `user_stopped`, `error`, `timeout`, `network_lost` (`:348`).

Field semantics that are not obvious from the names:
- `receiver_pub_ecdh` and `sender_pub_ecdh` are **SPAKE2 messages in hex**, not ECDH
  keys (`message.rs:26`). Their exact length is UNKNOWN (the crate prepends a byte);
  take vectors from Rust.
- `pin_proof` is `key.proof(Side::Sender)`; `confirm` is `key.proof(Side::Receiver)`
  (`crates/apps/openplay-sender/src/casting/openplay/handshake.rs:78-85`; `gate.rs:225-227`).
- SPAKE2 identities: `openplay-sender` and `openplay-receiver:<fingerprint>` where the
  fingerprint is lower-case hex with colons stripped (`pairing.rs:70-71`, `:190-196`).
  The receiver is `start_b`. The code is the password.
- Proof input: HMAC-SHA256 keyed by the SPAKE2 key over parts each prefixed by an
  8-byte big-endian length: `"confirm"`, side label (`"sender"`/`"receiver"`),
  fingerprint (`pairing.rs:181-188`, `:118-120`).
- Remembered proof: parts `"auth"`, side, receiver nonce, sender nonce, fingerprint,
  keyed by the stored secret (`pairing.rs:139-179`). Stored secret is
  `HMAC(key, "remember")` in hex (`pairing.rs:114-116`).
- The sender's `sender_id` is per receiver (`"openplay-"` + 32 hex of a keyed hash,
  `pairing.rs:126-136`), and the receiver stores secrets under it.
- `Ping` arrives about once a second; answer with a **real** local clock in
  `receiver_timestamp_ms`, not an echo (`crates/apps/openplay-receiver/src/net/session.rs:130-140`).
- `SessionEnd` from a connection that does not own the session is ignored
  (`CLAUDE.md`, flow step 6).
- Only one `SdpOffer` is handled; a second is ignored (`docs/protocols.md`, "What is
  still missing").

Kotlin traps (each gets a test vector):
- **Length is in Unicode scalar values, not UTF-16 units**: `MAX_NAME_CHARS` 64 is
  `chars().count()` (`message.rs:239`). Use `codePointCount`.
- The hidden-character set is a precise list (`message.rs:216-227`) plus Rust
  `char::is_control` (Unicode Cc). `trim()` in Rust is Unicode White_Space; Kotlin's
  differs in places. Vectors: `　　` and `   ` must be refused (`message.rs:396`).
- Hex is lower-case on output; accept either case on input only where Rust does
  (`pairing.rs` `from_hex` accepts both).
- Keep SDP to **H.264 and Opus only**. A stock libwebrtc answer lists many codecs and
  may exceed 16 KiB or negotiate a codec the sender cannot send. UNKNOWN until slice 0.
- `video_codec` in `session_accept` is `"h264"`, `audio_codec` is `"opus"` or null,
  and the sender lists `opus` only when sound is shared (`docs/protocols.md`).

`BitrateHint` (receiver to sender) is optional for v1: `docs/protocols.md` ties it to
`inbound-rtp` stats; libwebrtc's `getStats` exposes similar numbers, mapping UNKNOWN.

**Process rule:** every change to `message.rs`, `pairing.rs` or `PROTOCOL_VERSION`
runs the `android-parity` agent, and the shared fixtures (section 13) gain the new
vector in the same PR.

## 7. Touch-back: the design

### 7.1 Dependencies that do not exist

- **#93 (the v3 envelope)** and data channels in `webrtc.rs`: `docs/features-map.md:29-42`
  says every non-video ability rides a data channel and signaling gains a `Session` /
  `Ability { kind, request | grant | deny | stop }` envelope, with `PROTOCOL_VERSION`
  going 2 to 3. `grep` for `create-data-channel` and `on-data-channel` in `crates/`
  found **no hits**: no data channel exists. **Not built.**
- `openplay-link` is planned only (`docs/features-map.md`); today the grants live in
  `openplay-abilities` (`crates/abilities/openplay-abilities/src/lib.rs`).
- The input module is **logic only**: no portal, no transport, no UI, never run on a
  real desktop (`input/mod.rs:1-10`; `docs/features-map.md:106-114`). `InputInjector`
  has no real implementation yet; only `UrlOpener` does.
- The sender app has **no prompt UI and no code display** for abilities.

So touch-back cannot start until: data channels, the v3 envelope, a real Linux
injector (RemoteDesktop portal), and the indicator UI exist. Android work before that
is only the cast receiver.

### 7.2 Roles

| | Casting computer (OpenPlay sender app) | Android receiver |
|---|---|---|
| Cast role | sender | receiver (Allow + code) |
| Input role | **host**: `InputHost`, injector, prompt, indicator, take-back | **input sender**: `SenderInput`-like capture of touch |
| Authority | `SessionToken` minted by the host from the real connection (`input/mod.rs:48-63`) | `AuthenticatedGranted` only after the host's grant (`input/sender.rs:14-30`) |

### 7.3 Consent: Allow, then a code, on the computer

Follow the roadmap's rule ("its own permission, asked on the receiving computer with
Allow and then the 6-digit code", `docs/roadmap.md:26-28`). Flow, proposed:

1. A cast is already admitted (Allow + code, proof). **That grants nothing else**
   (`ability.rs:42-45`: `allows_always` is false for `Input`; features-map: allowing a
   cast never grants input).
2. The Android user turns on "Send touch to computer" (off by default, a visible
   switch) and the phone sends `Ability{ kind: input, request }` on the control data
   channel.
3. The computer shows an exclusive prompt: **"<name> wants to use its touch screen to
   control this computer. It will be able to do anything you can do here"** (reword of
   `ability.rs:48-53`; the name is the phone's, sanitised, marked as chosen by the
   sender-of-input). One prompt at a time, second asker gets `Busy` (`input/host.rs:153`).
4. **After Allow, the computer shows a fresh 6-digit code; the person types it on the
   phone.** A new SPAKE2 exchange with distinct identities (for example
   `openplay-input-controller` / `openplay-input-host:<DTLS or TLS fingerprint>`), not a
   reuse of `CodeExchange::start` as is, because that has the cast identities baked in
   (`pairing.rs:70-71`). One guess per Allow; a wrong code ends the request and starts
   the `Cooldowns` (`input/limits.rs`, 5 s doubling to 1 h per the threat model row 14).
5. Grant is **per session only**, never remembered; a remembered device does not skip
   the code for `Input` (threat model's open decision, which this note recommends
   closing as "code every time").
6. Only now does the host start its backend and **draw the indicator**; the session
   becomes Active only after the indicator is confirmed drawn (`input/session.rs`,
   `indicator_result`; threat model row 3).

Open: the binding fingerprint. The cast binds the TLS certificate of the signaling
connection. The data channel's authority is the DTLS fingerprint in the SDP, which is
trusted only because the signaling channel was authenticated by the cast proof
(`docs/browser-sender.md` section 2 argues this chain). Binding the input code to the
**DTLS fingerprint of the peer connection** is the intent. The exact construction needs
`crypto-reviewer` and is **UNKNOWN / not designed here**.

### 7.4 What the casting computer shows

A persistent, always-on-top indicator for as long as touch can act: **"<name> is
controlling your computer with touch"**, with a Stop button that cannot be covered by
the cast window, built from `Indicator` (`input/indicator.rs:11-50`, whose text API
carries only the checked name and today reports `keyboard: true, pointer: true`; needs a
touch wording; TAKE_BACK_HINT mentions a keyboard chord that a touch controller cannot
press, so reword). Take-back: Stop button always works, from any state
(`input/session.rs:233`, `take_back`). The Linux receiver-local take-back via
shortcut or tray is **NOT BUILT** (threat model row 10).

### 7.5 Transport

An ordered, reliable data channel labelled by ability; never signaling (the 50
messages per second cap would stall or close it, `server.rs:61`; threat model
"Deferred"). Cap message size (suggest 256 bytes) and rate. The `ConnectionId` of the
cast connection is the `SessionToken`. Heartbeat on the same channel; the host's
watchdog releases held buttons after 2 s and ends after 10 s of silence
(`input/limits.rs:45-47`).

### 7.6 Rate limits

Reuse the host's budgets (`input/limits.rs:54-69`): 1000 motion events per 1 s window,
100 button events, 8 ms motion coalescing, clamps (500 per event, 1000 per tick),
flood ends the session after 3 windows. The Android side should coalesce to at most
60 samples per second so it stays far below the budget; it must also rate-limit itself
so a stuck finger loop cannot flood. Limits only refuse or end; nothing accepts.

### 7.7 Events to add (needs a threat-model amendment)

Existing `InputEvent` has relative motion only. Add, behind the same `Input` grant:

- `PointerAbsolute { x, y }`: normalised to the **video content rectangle**, integers
  `0..=65535` (no floats on the wire, no NaN path, cf. row 12), with the frame
  dimensions the phone believes it is looking at, so the host can detect a resolution
  change and drop stale events.
- Reuse `Button` (left only in v1: tap is press+release at a point; long press is
  right button only if the owner says so) and `Scroll` (two-finger drag).
- No `Key` events from the phone in v1.

Events never reach logs, `Debug` prints fixed text (rows 16-17); the same scanning test
(`tests/shared_input_hygiene.rs`) must cover the new variants.

### 7.8 Host side (what the computer does)

Per the existing core: `InputHost<J: InputInjector>` with a real injector.
- **Linux:** the RemoteDesktop portal, asking only for Pointer (no Keyboard in v1),
  `PersistMode::DoNot`, no restore token (threat model, "Deferred"). Its absolute
  pointer method needs the ScreenCast stream the cast already uses; whether `ashpd`
  exposes it as needed, and whether the cast's stream can be shared with a
  RemoteDesktop session, is **UNKNOWN**. `uinput` needs elevated rights and is not
  recommended.
- **Windows and macOS: none.** Features-map cuts them for 2027. The UI must say the
  computer cannot take touch, from a capability in the v3 `SessionRequest`
  (not present today: `Capabilities` has only `supports_cursor`, `message.rs:287`).
- Not for window capture or a single-window cast in v1: absolute mapping to a window
  needs its geometry. Only full-monitor and Second Screen casts.

## 8. Touch UI, coordinate mapping, multi-touch

### 8.1 Touch UI requirements (receiver)

- Tap targets at least 48 dp (Android's common guidance; from memory); on a board
  larger. The PC receiver already enlarges egui for touch
  (`crates/ui/openplay-ui/src/lib.rs:51`, `apply_touch_sizes`); reuse its sizing as the
  reference.
- Fullscreen immersive with system bars hidden and `FLAG_KEEP_SCREEN_ON` while a cast
  or the Ready screen is up. The Allow and code sheets are opaque, centered, and cannot
  be dismissed by the system back gesture in a way that counts as Allow.
- Gestures that stay **local**: pinch zoom and pan of the picture, double tap to fit.
  They are never forwarded as touch-back events (otherwise zooming would click).
- When "Send touch to computer" is on: a one-finger touch on the picture goes to the
  computer; a visible **sending** badge and a Stop control stay on screen; a
  three-finger tap or a toolbar button toggles drawing vs control. Drawing mode keeps
  ink local, exactly as `window/video.rs` does ("a drawing touch is ink, never a
  button").
- Rotation: layout recomputed; no restart of the cast (handle config changes in the
  activity so WebRTC is not torn down).
- Accessibility: TalkBack labels on Allow, Deny, code. An accessibility service must
  never be able to press Allow on the user's behalf unattended: UNKNOWN how to
  prevent it on Android; at least no `importantForAccessibility` shortcuts for it and
  no auto-Allow setting (decision 8).

### 8.2 Coordinate mapping

Let the view be `Vw x Vh`, the decoded frame `Fw x Fh`. The picture is letterboxed
into the view: `s = min(Vw/Fw, Vh/Fh)`, content rect `R` of size `Fw*s x Fh*s`,
centered. For a touch at `(tx, ty)` in view pixels:
`u = (tx - R.x) / R.w`, `v = (ty - R.y) / R.h`. A touch **starting** outside `[0,1]`
is dropped (letterbox bars are not the screen). A touch that drags out is clamped to
the edge, then released normally. Send `(u, v)` as 0..=65535.

- **Rotation of the phone** only changes `R`; the frame is the computer's picture and
  does not rotate. Recompute on every layout change. A gesture in progress when the
  layout changes is **cancelled** with a release, never remapped mid-gesture.
- **Pinch-zoomed view:** map through the zoom transform; if zoomed, the visible
  sub-rectangle is what `(u, v)` addresses, still in frame units.
- **Resolution change mid-session** (sender window resized): the host compares the
  frame size in the event with its current capture and drops mismatches for a moment.
- **Multiple monitors on the computer, Second Screen:** the host owns the mapping from
  `(u, v)` to its capture area; the phone never knows desktop coordinates.
- **Cursor:** the video may include the drawn cursor (`supports_cursor`); the
  absolute pointer moves the real cursor, so the picture lags one round trip. Fine.
- Safe-area insets and notches: exclude from `R`.

### 8.3 Multi-touch limits

v1: **one active pointer**. A second finger is not sent; two fingers together mean
scroll (sent as `Scroll`) or local pan/zoom, chosen by a visible mode. No pinch to the
computer, no touch-down/touch-up with slots. The RemoteDesktop portal has touch
methods (from memory, unverified), so real multi-touch is possible later; it needs
slot limits (suggest max 2), a per-slot release-all, and new threat-model rows. Not v1.

## 9. Permissions, service and battery

- Manifest (from memory): `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, and
  `CHANGE_WIFI_MULTICAST_STATE` only if the app does its own multicast. No camera,
  microphone, location, contacts, storage. Fewer permissions is a feature for
  F-Droid and the privacy rule in `docs/roadmap.md` ("Private by default").
- **No foreground service in v1.** The receiver is only advertised and listening while
  the Ready screen is open and the screen is kept on. This dissolves the Android 14+
  foreground-service-type and notification-permission questions (whether
  `connectedDevice` or `mediaPlayback` fits is UNKNOWN). Revisit only if the owner
  wants "receiving while the screen is off" (decision 5).
- Battery: decoding uses `MediaCodec`; keep the screen at a modest brightness option;
  stop advertising and close the listener when the activity stops. Doze and app
  standby will cut network when the screen is off, so background receiving is
  explicitly unsupported.
- Never cast sound from a locked screen; audio focus: request transient focus while
  playing a cast.

## 10. Distribution

| | Google Play | F-Droid |
|---|---|---|
| Licence fit | GPL-3.0-or-later app; Play accepts GPL apps in practice (from memory), but the owner must be sure every contributor's code may be distributed there. UNKNOWN: whether the project holds that consent | GPL fits natively |
| Build | signed AAB, Play App Signing | built from source by F-Droid's server |
| Dependencies | prebuilt libwebrtc AAR is fine | **prebuilt binary blobs are the blocker** (UNKNOWN current policy for libwebrtc); a source build of libwebrtc is large |
| Permissions / policies | data-safety form: says "no data collected"; local network behaviour must be declared | no tracking, no Google Play Services (none used) |
| Review | store review of an app that "shows other computers' screens" and "sends touch" | review of anti-features (none expected) |

Recommendation: **sideload APK and F-Droid-style reproducible build first**, Play
after slice 4, so the release gate is not a store review (decision 9). Names:
do not use Apple trademarks anywhere in listings (`docs/features-map.md:61-63`).

## 11. STRIDE sketch

Scope: the Android receiver's signaling server, the gate, the cast media, and the
touch-back channel. Crypto details are in [crypto.md](crypto.md); the existing input
threats are in [shared-input-threat-model.md](shared-input-threat-model.md).

| | Threat | Control | Status |
|---|---|---|---|
| **S**poofing | A LAN peer advertises a lookalike receiver, or MITMs the pinned connection | `fp` pin on discovered receivers, never unpinned; SPAKE2 code bound to the cert fingerprint; sender refuses `SessionAccept` without the receiver proof (`docs/crypto.md` "The approval code") | Rust side exists; Android side to build and vector-test |
| S | A sender chooses a misleading name or reuses another's id | `check_name` rules ported exactly; never overwrite a saved id (`gate.rs`) | Android to build |
| S | A second connection claims the input session | `SessionToken` from the real connection, `Epoch`; second asker gets `Busy` | core built, transport not |
| **T**ampering | Altered SDP or ICE | TLS to a pinned cert, then proof; SDP size and candidate validation; DTLS fingerprint in SDP | to build |
| T | Touch events altered or injected from another peer | Data channel on the authenticated peer connection only; token check; ignore other channels | not built |
| **R**epudiation | "I never allowed that" | The host shows who and what, and the indicator names it; no logs of events. Nothing kept: no audit log of keystrokes by rule | by design |
| **I**nformation disclosure | Touch coordinates and gestures reveal what the person does on the computer, passwords typed on an on-screen keyboard | Never logged (`Debug` prints fixed text); not stored; Android must not put touch data in logcat, crash reports or analytics. No analytics SDK at all | rule; add a CI grep for Log calls in input code |
| I | Android screenshots and recents show the cast | `FLAG_SECURE` is an option for the video surface (decision 8) | open |
| I | Remembered secrets read from the phone | app-private storage, optional Keystore wrap, no cloud backup (`android:allowBackup=false`) | to build |
| **D**oS | Floods, connection hogs, repeated Allow prompts | per-IP and total caps, 15 s hello deadline, 50 msg/s, cool-down, `Busy` while a prompt is open (section 5) | to port |
| D | Touch flood to the computer | host budgets, flood ends the session (section 7.6) | core built |
| D | A held touch left down when the link drops | host watchdog releases (2 s), ends (10 s), release-all on every exit | core built |
| **E**levation | Casting grants control | `Ability::Input` is separate, never always, a cast approval leaves it unasked; own Allow + own code | core built; wiring not |
| E | Touch reaches a consent prompt on the computer and approves something | prompt suspends input while open, events dropped (threat model row 5); the app must set the cast-prompt flag | core built; app wiring not |
| E | A malicious app on the phone presses Allow (overlay, accessibility) | `filterTouchesWhenObscured` on Allow, no auto-allow, FLAG_SECURE optional; UNKNOWN how far Android lets this be enforced | open |
| E | The phone controls a Windows or macOS computer | no injector exists there; capability says so | by absence |

New risks this introduces that the PC receiver does not have: a general-purpose
phone runs other apps (overlay, accessibility, screen recorders), and the Allow button
is a tap on a screen those apps may read or cover.

## 12. Test plan, by tier

Tiers are those in `docs/features-map.md:46-58`.

| Tier | What | Runs in CI without a device |
|---|---|---|
| 1 | Rust: `pairing.rs` vectors exported as JSON fixtures (SPAKE2 messages, proofs, fingerprint inputs, remembered proofs, `check_name` cases). Kotlin: JVM unit tests (JUnit, no Android classes) replay them against the gate and `check_name` port; `validate()` bounds; JSON parse of every message; coordinate mapping (letterbox, rotation, zoom) as pure functions | **Yes**, with a JDK and Gradle (Gradle is not in this environment) |
| 1 | Rust JNI crate: unit tests on the host (`cargo test`), and the existing cross-platform and MSRV jobs cover it automatically (`CLAUDE.md`, "Platform gating") | Yes |
| 2 | A Kotlin gate against the **real Rust `SignalingClient` and sender handshake** in one process on the host (JVM test launching a Rust test helper binary, or the reverse): the strongest no-device check of interop, including wrong code, wrong cert, `Busy`, cool-down | Yes with a built helper; design cost UNKNOWN |
| 2 | Touch-back with the fake injector (`platform/fake.rs`): request, prompt, code, grant, data, stop, second asker `Busy`, flood, release on drop | Yes (Rust) |
| 2 | Hygiene test: marker digits through touch events never appear in `Debug` or logs (extend `tests/shared_input_hygiene.rs`) | Yes |
| 3 | Android emulator or a device: `NsdManager` registration visible to `avahi-browse`, TLS handshake pinned, hardware H.264 decode, rotation, immersive mode, drawing | **Emulator only partly**: emulator networking is NAT'd, mDNS across it is UNKNOWN. By hand |
| 3 | Linux RemoteDesktop portal moves the pointer from a fake touch stream | By hand on GNOME |
| 4 | Real phone and real Linux computer: cast, code, remembered, touch-back, pull the Wi-Fi with a finger held; photo and log per `docs/two-machine-test.md` | By hand. **Nothing is called working before this** |

CI cost: an `android` job (JDK, Android SDK, NDK, Gradle, `cargo-ndk`) path-filtered to
`android/**` and the JNI crate, **not** in the existing required `scripts/check`
path at first; the Android SDK is heavy for the `ci-image.yml` image (`docs/ci-image-switch.md`),
so run it in a separate container or setup action. UNKNOWN: the runner image's
preinstalled SDK. Add the JNI crate to the workspace so `cargo deny check` (licences,
advisories) covers its dependencies; the Gradle side needs its own licence check
(UNKNOWN tool) because `cargo deny` does not see it.

## 13. Delivery plan (slices)

Each slice ends with a pasted check, and is labelled "built" not "works" until tier 4.

- **Slice 0, spike (no product code).** Install SDK/NDK/Gradle on a machine that has
  them. (a) Can libwebrtc on a real phone answer a real `webrtcbin` offer from the
  Linux sender, limited to H.264 + Opus, with the answer under 16 KiB, and show
  frames? (b) Does the `pairing.rs` crate build for `aarch64-linux-android` via
  `cargo-ndk`, and does a Kotlin call through JNI interoperate with the Rust sender
  code exchange? (c) Measure APK size per ABI with and without libwebrtc. (d) Does
  `NsdManager` publish a 64-char `fp` that `ReceiverBrowser` reads? Write the numbers
  into this document. Exit: yes/no for each, or choose fallback B.
- **Slice 1, skeleton + discovery.** Gradle project in `android/`, the manifest above,
  Ready screen, `NsdManager` registration, self-signed P-256 certificate and its `fp`,
  a TLS WebSocket server that answers `ping`. No gate yet. Tier 1 only.
- **Slice 2, the gate (security slice, `consent-reviewer`, `crypto-reviewer`).** Kotlin
  gate with the Allow and code UI, JNI crypto, remembered devices, cool-down, `Busy`,
  fixtures from Rust. Everything in section 5, with the conformance tests in section 12.
  No media yet; the sender stops at `SessionAccept`.
- **Slice 3, media.** SDP answer, ICE, hardware decode, fullscreen video, rotation,
  stats, Opus. Tier 3 then 4 for "an Android phone shows a cast".
- **Slice 4, touch UI + local drawing + board mode.** Targets, gestures, annotate.
  Receiver-local; no protocol change.
- **Gate for slice 5 onward: #93 and `PROTOCOL_VERSION` 3 are built and have their own
  tests; a real `InputInjector` exists on Linux.** Otherwise stop here.
- **Slice 5, touch-back, trackpad mode.** Data channel, host prompt + code + indicator,
  relative motion and buttons through the **existing** event set; fake-injector tests.
- **Slice 6, touch-back, direct touch.** `PointerAbsolute`, mapping (section 8.2), amended
  threat model, portal absolute pointer. Tier 3 then 4.
- **Slice 7, distribution.** Reproducible build, F-Droid metadata or Play listing, the
  `android` CI job made required.

## 14. Blast radius

- New: `android/` (Gradle project; `docs/restructure-plan.md:62` reserved the name),
  one small JNI crate (name UNKNOWN, proposed under `crates/`, created in the same
  change as its code, per `docs/restructure-plan.md:131`).
- Existing crates touched: none until touch-back. Then `openplay-protocol`
  (`message.rs`, v3 envelope, `PROTOCOL_VERSION` 2 to 3, which stops **every** old
  build interoperating, including Android 2), `openplay-common`, `openplay-pipeline`
  (`webrtc.rs` data channels), `openplay-abilities` (input events, indicator wording,
  a real injector), both app crates (prompt, indicator).
- Test tiers: 1 and 2 in CI for Rust and JVM logic; 3 and 4 by hand.
- CI: a new job, new Android toolchain, a new licence check path.
- `CLAUDE.md` says "Sixteen crates" and lists crate responsibilities; adding a crate
  changes that text in the same PR.

## 15. Open decisions for the owner (with recommendations)

1. **Media stack:** libwebrtc (recommend) or GStreamer Android? Decide after slice 0.
2. **Gate in Kotlin or shared Rust?** Recommend Kotlin with Rust-generated vectors; extract to
   Rust only if drift appears.
3. **Amend `android-parity.md`** ("not by sharing Rust code") to allow the Rust crypto
   crate. Recommend yes, for crypto only.
4. **Touch-back prompt on the computer, Allow + code every time, per session.**
   Recommend yes, and closing the threat model's open decision as "code every time".
   This inverts the brief's "receiver shows Allow and code" for touch-back; confirm.
5. **Foreground service / background receiving.** Recommend none in v1.
6. **`max_screens` on a phone.** Recommend 1.
7. **Wrap remembered secrets with Android Keystore.** Recommend yes.
8. **`FLAG_SECURE` on the video** (prevents screenshots of a cast) and an explicit
   "no auto-Allow ever" rule. Recommend both on by default, FLAG_SECURE switchable.
9. **Distribution order.** Recommend sideload + F-Droid-style first, Play later.
10. **Trackpad vs direct touch first.** Recommend trackpad first (slice 5), direct touch
    after (slice 6), because the first needs no new event kind.
11. **Windows and macOS hosts for touch-back:** none in 2027 per the features map;
    confirm that the Android UI says so.

## 16. What could not be verified

- Nothing was built or run. No Android toolchain here.
- Android API behavior (`NsdManager` TXT handling, multicast, foreground service
  types, local-network permission, `filterTouchesWhenObscured`, `FLAG_SECURE`):
  from memory.
- libwebrtc AAR source, version, licence text, size, H.264 support and SDP size:
  not checked. GStreamer Android licence and size: not checked.
- Play and F-Droid policy on GPL-3.0 and prebuilt binaries: not checked.
- RemoteDesktop portal absolute-pointer and touch methods and the `ashpd` surface:
  from memory, not checked.
- Whether a JVM SPAKE2 library matches the Rust `spake2` crate: not searched.
- The SPAKE2 message length and whether the Android build of `spake2`,
  `curve25519-dalek` compiles for Android targets: not built.
- The data channels, v3 envelope (#93) and any touch event type do not exist, so
  section 7 is a design against a base that is not there.
