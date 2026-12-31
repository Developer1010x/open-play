# Android receiver and sender, with touch-back: design note

Status: **partly built. The code is under `android/`; see
[`android/README.md`](../android/README.md) for what exists and what has been
tried.** Written 15 December 2026, revised 16 December 2026 after the owner
decided that **Android phones and tablets are both receivers and senders; only
smart boards are receiver-only** (no Share page). The text below was written
before the code. Sections 9a and 9b are new for the sender role and the board build.
Their letters avoid renumbering the sections other documents may cite.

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

An app that is an OpenPlay **receiver on every Android device** (a phone, tablet or
smart board shows a cast, with a **touch** UI) and, on **phones and tablets only**, an
OpenPlay **sender** (the device shares its own screen to a receiver). The owner has
decided this; it replaces the earlier plan of receiver first and no sender, which was
`docs/roadmap.md:100` ("Do the Android receiver first: it has no screen capture to
write"). That roadmap line and the table above it (`docs/roadmap.md:97-98`) still say
the old thing and need the same decision recorded in the same change that starts
the code. The rest of this section is about the receiver and touch-back. Touch on that receiver can also be sent **back** to the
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
5. **Does the sender dissolve into the receiver work?** Partly. The wire format, the
   code exchange and the pin rule are shared (section 9a), so slices 1-4 are not
   wasted by it. Capture, the foreground service and the consent dialog are new
   surface and are not dissolved by anything.
6. **Is it necessary to run in the background?** No. CLAUDE.md says the PC app's
   receiving "is off till the user starts it"; the same rule dissolves the
   foreground-service question for v1 (section 9, for receiving). **Sharing is different**: it needs a foreground service
(section 9a).

## 2. Goals and non-goals

Device matrix (owner decision):

| Device | Receive | Share (send) |
|---|---|---|
| Phone | yes | yes |
| Tablet | yes | yes |
| Smart board | yes | **no**: no Share page, and no Share code in the build (section 9b) |

Goals (v1):
- Receive one OpenPlay cast (H.264 video, optional Opus) on Android, discovered by
  mDNS or by IP, behind the **same** Allow, then 6-digit code gate.
- Touch UI usable on a phone and a large board: fullscreen, big targets, rotation.
- Local drawing over the video (parity with `window/annotate.rs`), receiver-local.
- Share the Android screen to one OpenPlay receiver from a phone or tablet, behind the
  **same** Allow, code and proof, with the sender-side pin rule (section 9a).
- Later slices: touch-back as an `Input` ability, off by default, its own prompt.

Non-goals:
- Sharing from a **smart board** build, and AirPlay or Miracast **sending** from
  Android.
- Sharing Android audio in v1 (decision 13), and casting to more than one receiver
  at once (decision 15).
- Miracast receiving. (AirPlay receiving was a non-goal until the maintainer asked
  for it on 24 December 2026: "Receive from Apple devices", `android/README.md`.)
  Camera Link and Notice Sync (they need the app, but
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
  accept the interop risk. The sender role needs the same crate for the other half of
  the exchange (section 9a), so the argument for Rust crypto gets stronger, not weaker.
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

A+ also serves the sender: libwebrtc offers, `MediaCodec` encodes, the same JNI crate
produces the sender half of the code exchange (`CodeExchange::start(Side::Sender, ..)`,
`pairing.rs:67`).

Cost of A+: the gate state machine (Allow, code, remembered proof, cool-down, `Busy`)
exists a **second time**, in Kotlin, and with the sender role the handshake logic
exists **twice in Kotlin**: the receiver gate, and the sender's proof state machine
(a port of `handshake.rs`, section 9a). That is the main security cost. Mitigation: a
conformance suite of Rust-generated transcripts replayed against Kotlin, **in both
directions** (Kotlin gate against a Rust sender, Kotlin sender against a Rust gate;
section 12).
The alternative, extracting a GStreamer-free `gate` into a shared crate and calling it
over JNI, is cleaner and larger; it is decision 2. Recommendation: **start with the
Kotlin gate + conformance vectors**, and extract only if the vectors keep drifting.

## 4. Discovery

As a **receiver**, Android only **advertises**. (As a sender it browses; section 9a.)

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

**Built (JVM only, #186):** `android/core-net` has the certificate, its `fp` and
this server with every limit below;
[android-development.md](android-development.md#signaling-server-limits-core-net)
lists where each is enforced, and `scripts/android-net-interop` runs the real Rust client against it
over loopback (pinned connect works, a wrong fingerprint is refused). Not built:
the `NsdManager` advertisement, and nothing has run on a phone.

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
   (`gate.rs:21`). `PROTOCOL_VERSION` is **3** since #168 (`crates/core/openplay-common/src/lib.rs:28`; it was 2 up to v0.2.0), so the Android app must send `protocol_version: 3` from its first build, or every receiver answers `version_mismatch`.
2. No `"h264"` in `video_codecs` gives `no_compatible_codecs` (`gate.rs:34`).
3. A request on a connection that already owns a session, or already has a prompt,
   is **ignored** and the first request's data stays (`gate.rs:42-53`).
4. A source IP in cool-down gets `busy`, with the seconds left in `wait_secs`
   (rounded up), and the socket is closed. Cool-down is 10 s,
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

**Built (JVM only, #187):** the gate is `android/core-protocol`'s `Gate`;
`android/core-crypto` runs it over the real `pairing.rs` through the JNI crate
(`JniPairingEngine`) and keeps remembered senders in Rust's `paired-senders.json`
format (`PairedSendersFile`); `android/core-net`'s `ReceiverSession` joins it to the
server on one thread. `scripts/android-pairing-interop` runs a Rust sender's handshake
(`pairing_probe`, a mirror of `handshake.rs`) against it on a desktop JVM: Allow and
the shown code get in, a wrong code and a second guess on one Allow are refused, a
second sender gets `busy`, a remembered sender skips the code but not Allow. This
answers slice 0 (b) on the desktop only: the crate has not been built for Android.
Not built: the Allow and code screens.

The **receiver app shows Allow and the code**. The Android UI must make Allow a
physical tap that cannot be triggered by the video surface, a notification action, an
accessibility service or a deep link. The code is shown only after Allow, to the
person at the receiver, and is typed at the sender.

Secrets at rest: the Rust `PairedStore` writes plain JSON with mode 0600 (`docs/crypto.md`,
"Remembered devices"). On Android use app-private storage; wrapping with an Android
Keystore key is an improvement, decision 7.

## 6. Wire parity from PROTOCOL_VERSION 3

The table below was written against protocol 2 and is still right for the session
messages. Protocol 3 (#168) adds two things Android must mirror: a `SessionAccept`
field `data_channels` (a missing field means `false`), and an `ability` message,
`{"type":"ability","kind":"files","action":"request|grant|stop"}` or
`{...,"action":"deny","reason":"denied|busy|unsupported"}`. `kind` must match
`^[a-z][a-z0-9_]{0,31}$` and not be `openplay`. Ignore an unknown `action` or `reason`, answer a
`request` for an ability the app does not have with `deny`/`unsupported`, and never answer
`grant`, `deny` or `stop`. A message that fails these checks is dropped by the other side
with no reply (`docs/protocols.md`, "Abilities and data channels"). Kotlin vectors for
these belong in the shared fixtures.

Everything is `#[serde(tag = "type", rename_all = "snake_case")]`
(`message.rs:4-6`): a JSON object with a `"type"` string and the fields flat beside
it. A unit variant is `{"type":"ice_complete"}`. Kotlin must **ignore unknown fields**
(serde does by default), treat a missing `Option` as null, and a missing `paired` as
`false` (`message.rs:14`). Limits are enforced by `validate()` (`message.rs:120-207`).

| `type` | Fields | Direction (Android is the receiver) | Limits |
|---|---|---|---|
| `session_request` | `sender_id`, `display_name`, `protocol_version`, `capabilities`, `paired` | in | names via `check_name`; codecs <= 16 of <= 32 chars |
| `session_accept` | `receiver_id`, `negotiated {video_codec, audio_codec?, max_bitrate_kbps, framerate}` | out | `receiver_id` via `check_name` |
| `session_reject` | `reason`, `wait_secs?` | out | `wait_secs` only with `busy` for a source in cool-down |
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
  says every non-video ability rides a data channel and signaling gains an
  `Ability { kind, request | grant | deny | stop }` message beside the session messages, with
  `PROTOCOL_VERSION` going 2 to 3. **Built in #168** (`crates/media/openplay-pipeline/src/data_channel.rs`,
  the base channel `openplay`, `message.rs`); no ability uses it yet, and it has not been
  run between two machines. This note was written before #168 and has been updated for it.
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

- Receiver manifest (from memory; the sender adds more, section 9a): `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, and
  `CHANGE_WIFI_MULTICAST_STATE` only if the app does its own multicast. No camera,
  microphone, location, contacts, storage. Fewer permissions is a feature for
  F-Droid and the privacy rule in `docs/roadmap.md` ("Private by default").
- **No foreground service for receiving in v1.** (Sharing needs one; section 9a.)
  The receiver is only advertised and listening while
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

## 9a. Android as a sender (phone and tablet)

Facts from the tree that the Android sender must match:
- A **discovered** receiver needs **both an address and a fingerprint**, never falling
  back to unpinned TLS; only a receiver **added by IP** connects unpinned, and there
  the code is what authenticates it (`CLAUDE.md`, "Receivers added by IP"; the code:
  `client_config_pinned` at `crates/core/openplay-crypto/src/tls.rs:74`,
  `client_config_unpinned` at `:111`, chosen by whether a fingerprint is present at
  `crates/apps/openplay-sender/src/casting/openplay/connect.rs:49-56`;
  `ManualOpenPlay` is a separate variant at
  `crates/apps/openplay-sender/src/receiver_list.rs:31` so nothing from the network can
  switch pinning off). Android must keep that split in its types, not in a flag.
- The sender refuses a `SessionAccept` from a receiver that has not proved the code
  (`handshake.rs:49-50`, check at `:165-169`). The proof is built from
  `CodeExchange::start`, `finish`, `SessionKey::proof/verify`
  (`crates/core/openplay-crypto/src/pairing.rs:67`, `:83`, `:104`, `:109`) and the
  remembered path `auth_proof` / `verify_auth_proof` (`pairing.rs:139`, `:152`).
- Exactly one peer offers: the sender is `Role::Offerer`
  (`crates/apps/openplay-sender/src/casting/openplay/session.rs:101`;
  `crates/media/openplay-pipeline/src/webrtc.rs:21`). The receiver validates SDP to
  16 KiB (`MAX_SDP_BYTES`, `crates/core/openplay-protocol/src/message.rs:90`, `:137`).
- The sender has an optional "Stop after" (`crates/apps/openplay-sender/src/app/options.rs:202`)
  and reconnects a lost OpenPlay session, **asking Allow again** (`CLAUDE.md`, "No time
  limit on casts by default"; reconnect logic lives in `casting/openplay/session.rs`
  and `mod.rs`, details not re-read here: UNKNOWN).

Design, per part:

| Part | Proposal |
|---|---|
| Capture | `MediaProjection`, started through the system consent dialog every time (no stored projection token; see STRIDE). Capture goes to a `Surface` feeding the encoder. |
| While sharing | A **foreground service** with a persistent notification that names the receiver and has a Stop action. Type and permission rules differ by Android version: UNKNOWN, from memory. |
| Encode | `MediaCodec` hardware H.264 (through libwebrtc's encoder factory or fed directly: slice 0 decides). Never a hardcoded encoder, in the spirit of `probe_best_encoder()` in `CLAUDE.md`; fall back to a software encoder if none. H.264 only, because the receiver gate refuses anything else (`gate.rs:34`). |
| Discovery | Browse `_openplay._tcp` with `NsdManager` and hold a multicast lock while browsing (API and need for the lock: UNKNOWN, from memory). Keep only entries with a valid address **and** a valid `fp`; apply the same `clean_text` rules to the name (`record.rs`); cap the list (the Linux list caps at 64, `crates/apps/openplay-sender/src/app/list.rs:12`). |
| Add by IP | Allowed; connects unpinned, shows "the code is the check", and a remembered one comes back as the by-IP kind, as on Linux (`remembered.rs:5`). |
| Handshake | Kotlin port of `handshake.rs` states (`NotAsked`, `CodeWanted`, `CodeSent`, `SecretSent`, `Verified`), JNI for the SPAKE2 and HMAC. A wrong-order message or a `SessionAccept` before `Verified` aborts. No timeout that accepts: wait for Allow with Stop checked, as the Linux sender does. |
| Sender name | The user's configured display name, sent through the same `check_name` rules; the receiver treats it as untrusted anyway. |
| Remembered receivers | Per-receiver secret and `sender_id_for(install_id, fingerprint)` (`pairing.rs:126`), stored under an **Android Keystore** key (decision 7 now covers both roles). Never in logs or backups. |
| Offer | libwebrtc as `Role::Offerer`, limited to H.264 (and Opus if audio is ever added), offer under 16 KiB, trickle ICE both ways. Whether libwebrtc's offer is accepted by our receiver is slice 0 question (e). |
| Stop | A Stop action in the notification and the app; "Stop after N min" as on Linux; stopping ends the projection, the codec, the service and sends `session_end`. |
| Reconnect | A lost session is reconnected only by running the whole gate again (Allow asked again), never by replaying the old accept. |
| Audio | Not in v1. Android has `AudioPlaybackCapture` (API 29+, from memory; apps can opt out of being captured, UNKNOWN details). Today audio is Linux-only (`CLAUDE.md`, "Audio is OpenPlay only"). Decision 13. |

Manifest additions (from memory): the foreground-service permission and its type, plus
`CHANGE_WIFI_MULTICAST_STATE` for browsing. `MediaProjection` itself needs no manifest
permission, only the dialog. Exact names and the Android 14+ rules: UNKNOWN.

Receiver list and cast status text follow the same rule as the PC app: a live cast's
status must not contain "ended", "failed", "stopped" or "error" (`CLAUDE.md`).

## 9b. Board mode: a separate build, not a setting

Smart boards are receive only. Proposal: a **product flavor** (`board`) next to
`phone`. The board APK then contains **no Share code, no `MediaProjection` use, no
foreground-service declaration and no capture permission**: they are in a source set
and manifest the board flavor does not include.

Why: a wall board is in a room full of people. If Share were a runtime setting, a
person at the board (or something that can reach its settings) could turn it into a
screen-capturing device, and a store listing or permission screen would show capture
rights the board never needs. A build flavor makes the question "can this board
capture?" answerable by reading the manifest, and removes a code path a bug could
reach.

Alternative: one APK, a runtime "role" setting (simpler to ship and test, one store
listing, one set of CI jobs). It loses on the reason above: the capability exists in
the binary, so only the setting stands between a board and capture.

Cost: two flavors in CI and two signing and listing paths (UNKNOWN effort); shared
code must not import from the phone-only source set. **Owner decision (decision 14(a));
recommendation: build variant.** The slice 4 UI work targets the board flavor first.

## 10. Distribution

| | Google Play | F-Droid |
|---|---|---|
| Licence fit | GPL-3.0-or-later app; Play accepts GPL apps in practice (from memory), but the owner must be sure every contributor's code may be distributed there. UNKNOWN: whether the project holds that consent | GPL fits natively |
| Build | signed AAB, Play App Signing | built from source by F-Droid's server |
| Dependencies | prebuilt libwebrtc AAR is fine | **prebuilt binary blobs are the blocker** (UNKNOWN current policy for libwebrtc); a source build of libwebrtc is large |
| Permissions / policies | data-safety form: says "no data collected"; local network behaviour must be declared | no tracking, no Google Play Services (none used) |
| Review | store review of an app that "shows other computers' screens", "sends touch" and, with the sender role, **captures the screen** (store rules for projection and foreground services: UNKNOWN) | review of anti-features (none expected) |

Recommendation: **sideload APK and F-Droid-style reproducible build first**, Play
after slice 5, so the release gate is not a store review (decision 9). Names:
do not use Apple trademarks anywhere in listings (`docs/features-map.md:61-63`).

## 11. STRIDE sketch

Scope: the Android receiver's signaling server, the gate, the cast media, the
touch-back channel, and the Android sender (rows marked *sender*). Crypto details are in [crypto.md](crypto.md); the existing input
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
| S *sender* | A LAN peer advertises a receiver with a copied name, or the sender connects unpinned to something that answered mDNS | Discovered receivers need address **and** `fp`, pinned TLS, no fallback (`connect.rs:49-56`); only add-by-IP is unpinned and the SPAKE2 code is bound to the certificate fingerprint (`docs/crypto.md`) | rule exists in Rust; Android to build and vector-test |
| S *sender* | A fake receiver sends `SessionAccept` to get the screen | Refuse accept unless proof `Verified` (`handshake.rs:165-169`); Kotlin port tested against Rust receivers | to build |
| T *sender* | The proof check is skipped by a message-order trick (accept before challenge, repeated challenge) | A state machine with no transition to accept except from `Verified`; tests for every out-of-order message | to build |
| I *sender* | Capture of the wrong content, or capture left on after Stop (projection, codec, service not released; a notification or secure window captured) | Only start after the system dialog; Stop ends projection, encoder and service together and on every error path; `FLAG_SECURE` windows are black in capture (from memory); privacy-reviewer on the slice | to build; behavior UNKNOWN until tried |
| I *sender* | Nothing shows that sharing is on | Foreground notification with the receiver name and Stop, plus the system's own capture indicator (from memory, version-dependent); in-app banner | to build |
| E *sender* | A projection token or result Intent is stored or reused to start capture later without the dialog | Never persisted; each cast asks again; the token is dropped on stop | to build |
| S/E *sender* | A malicious receiver name in the list (control or bidi characters, long text, look-alike of a trusted name) | `clean_text` and `check_name` ported with vectors, length in code points; show the pinned fingerprint's short form beside the name for remembered receivers | to build |
| E *sender* | A second app on the phone triggers sharing (intent, deep link, accessibility) | The start action is not exported, the system dialog is the consent, no auto-start, no intent that starts a cast | to build |

New risks this introduces that the PC receiver does not have: a phone that shares
its screen exposes whatever else is on it (messages, one-time codes), which a PC
share window mostly does not; and a general-purpose
phone runs other apps (overlay, accessibility, screen recorders), and the Allow button
is a tap on a screen those apps may read or cover.

## 12. Test plan, by tier

Tiers are those in `docs/features-map.md:46-58`.

| Tier | What | Runs in CI without a device |
|---|---|---|
| 1 | Rust: `pairing.rs` vectors exported as JSON fixtures (SPAKE2 messages, proofs, fingerprint inputs, remembered proofs, `check_name` cases). Kotlin: JVM unit tests (JUnit, no Android classes) replay them against the gate and `check_name` port; `validate()` bounds; JSON parse of every message; coordinate mapping (letterbox, rotation, zoom) as pure functions | **Yes**, with a JDK and Gradle (Gradle is not in this environment) |
| 1 | Rust JNI crate: unit tests on the host (`cargo test`), and the existing cross-platform and MSRV jobs cover it automatically (`CLAUDE.md`, "Platform gating") | Yes |
| 1 | Sender role: conformance vectors replayed the other way (Rust receiver gate transcripts against the Kotlin sender; every out-of-order message; accept without proof refused) | Yes |
| 2 | A Kotlin gate against the **real Rust `SignalingClient` and sender handshake** in one process on the host (JVM test launching a Rust test helper binary, or the reverse): the strongest no-device check of interop, including wrong code, wrong cert, `Busy`, cool-down; and the mirror, a Kotlin sender against the real Rust receiver gate | Yes with a built helper; design cost UNKNOWN |
| 2 | Touch-back with the fake injector (`platform/fake.rs`): request, prompt, code, grant, data, stop, second asker `Busy`, flood, release on drop | Yes (Rust) |
| 2 | Hygiene test: marker digits through touch events never appear in `Debug` or logs (extend `tests/shared_input_hygiene.rs`) | Yes |
| 3 | Android emulator or a device: `NsdManager` registration visible to `avahi-browse`, TLS handshake pinned, hardware H.264 decode, rotation, immersive mode, drawing; sender: projection dialog, foreground service lifetime, hardware encode, `NsdManager` browse | **Emulator only partly**: emulator networking is NAT'd, mDNS across it is UNKNOWN. By hand |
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
  `NsdManager` publish a 64-char `fp` that `ReceiverBrowser` reads? (e) **Can libwebrtc's
  offer, limited to H.264, be accepted by our receiver** (under 16 KiB, answered by
  `webrtcbin`)? (f) **Can `MediaProjection` plus `MediaCodec` feed that offer** (frames
  arrive and show)? Write the numbers into this document. Exit: yes/no for each, or
  choose fallback B.
- **Slice 1, skeleton + discovery.** Gradle project in `android/`, the manifest above,
  Ready screen, `NsdManager` registration, self-signed P-256 certificate and its `fp`,
  a TLS WebSocket server that answers `ping`. No gate yet. Tier 1 only.
- **Slice 2, the gate (security slice, `consent-reviewer`, `crypto-reviewer`).** Kotlin
  gate with the Allow and code UI, JNI crypto, remembered devices, cool-down, `Busy`,
  fixtures from Rust. Everything in section 5, with the conformance tests in section 12.
  No media yet; the sender stops at `SessionAccept`.
- **Slice 3, media.** SDP answer, ICE, hardware decode, fullscreen video, rotation,
  stats, Opus. Tier 3 then 4 for "an Android phone shows a cast".
- **Slice 4, touch UI + local drawing + board flavor.** Targets, gestures, annotate,
  and the `board` product flavor (section 9b). Receiver-local; no protocol change.
  Slices 0-4 are the board APK and the receiver half of the phone app.
- **Slice 5, the Android sender (security slice; `crypto-reviewer`, `consent-reviewer`,
  `privacy-reviewer` for capture).** Phone flavor only: browse with the pin rule, add by
  IP, the handshake and proof (Kotlin port of `handshake.rs`, JNI crypto, Keystore
  secrets), `MediaProjection` capture with the system dialog and the foreground service,
  `MediaCodec` encode, libwebrtc offer, Stop and Stop-after, reconnect asks Allow. One
  receiver at a time, not while receiving (decisions 14(c), 15). Tier 1 vectors in both
  directions, tier 2 against the real Rust receiver, then 3 and 4 by hand. It cannot
  start before slice 0 answers (e) and (f), and the board APK must still build without
  it.
- **Gate for slice 6 onward: #93 and `PROTOCOL_VERSION` 3 are built (#168, tested in
  process only); a real `InputInjector` exists on Linux (not yet).** Otherwise stop here.
- **Slice 6, touch-back, trackpad mode.** Data channel, host prompt + code + indicator,
  relative motion and buttons through the **existing** event set; fake-injector tests.
- **Slice 7, touch-back, direct touch.** `PointerAbsolute`, mapping (section 8.2), amended
  threat model, portal absolute pointer. Tier 3 then 4.
- **Slice 8, distribution.** Reproducible build, F-Droid metadata or Play listing, the
  `android` CI job made required.

## 14. Blast radius

- New: `android/` (Gradle project; `docs/restructure-plan.md:62` reserved the name),
  one small JNI crate (name UNKNOWN, proposed under `crates/`, created in the same
  change as its code, per `docs/restructure-plan.md:131`).
- The sender role touches no existing Rust crate (it reuses `pairing.rs`, the wire
  format and the fixtures); the Android `phone` and `board` flavors, the Android CI
  job and the `android-parity` agent text do change (section 9b, decision 3).
  `docs/roadmap.md:97-100` needs updating.
- Existing crates touched: none until touch-back. Then `openplay-protocol`
  (`message.rs`, ability messages; `PROTOCOL_VERSION` 2 to 3 was done in #168 and stops **every** v2
  build interoperating; Android is built against 3 from the start), `openplay-common`, `openplay-pipeline`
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
10. **Trackpad vs direct touch first.** Recommend trackpad first (slice 6), direct touch
    after (slice 7), because the first needs no new event kind.
11. **Windows and macOS hosts for touch-back:** none in 2027 per the features map;
    confirm that the Android UI says so.
12. **Recorded owner decision:** phones and tablets are both receiver and sender; boards
    are receive only. Update `docs/roadmap.md:97-100` accordingly.
13. **Android audio sharing** (`AudioPlaybackCapture`). Recommend not in v1: audio is
    Linux-only today and this adds a capture permission and an opt-out behavior to learn.
14. **(a) Board as a build flavor** (section 9b), not a runtime setting. Owner decision;
    **recommend yes**. **(c) A phone shares while it is also receiving:** recommend
    **not at the same time in v1**. Two exclusive gates and two sets of consent surfaces
    on one small screen, and a receiver showing its own cast while capturing the screen
    risks a mirror loop and shows the Allow prompt inside the capture.
15. **Max receivers a phone can cast to.** The Linux sender allows up to 5
    (`MAX_SCREENS`, `crates/core/openplay-common/src/config.rs:26`, and
    `app/casts.rs:28`). Recommend **1** in v1: one projection, one encoder, one
    consent.

## 16. What could not be verified

- Nothing was built or run. No Android toolchain here.
- Android API behavior (`NsdManager` TXT handling, multicast, foreground service
  types, local-network permission, `filterTouchesWhenObscured`, `FLAG_SECURE`):
  from memory.
- libwebrtc AAR source, version, licence, size, H.264 decode and SDP size: checked in
  section 17 (emulator only). GStreamer Android licence and size: not checked.
- Play and F-Droid policy on GPL-3.0 and prebuilt binaries: not checked.
- RemoteDesktop portal absolute-pointer and touch methods and the `ashpd` surface:
  from memory, not checked.
- Whether a JVM SPAKE2 library matches the Rust `spake2` crate: not searched.
- The SPAKE2 message length and whether the Android build of `spake2`,
  `curve25519-dalek` compiles for Android targets: not built.
- Sender facts, all from memory: `MediaProjection` needs a user-consent dialog and,
  on recent Android, a foreground service of a specific type and a started-before-use
  order; `MediaCodec` exposes a hardware H.264 encoder on most devices; libwebrtc can
  be used as an offerer and its stock offer lists many codecs (so H.264 must be forced);
  `AudioPlaybackCapture` exists from API 29 with app opt-out; `NsdManager` browsing and
  the multicast lock; the system's capture indicator; store rules for projection.
  None checked.
- Not re-read: the sender's reconnect code, so the exact "asks Allow again" path is
  from `CLAUDE.md` only.
- The data channels and ability messages (#93, #168) exist but are tested in process only; no touch
  event type exists, so section 7 is still a design against a base that is not complete.

## 17. Slice 0 (A0) results: media (#183), 22 Dec 2026

What ran where: everything below ran on the **Android emulator** (AVD `openplay36`,
Android 16 / API 36 `google_apis` x86_64 image, 2 cores, on a 4-core Linux laptop that
also ran the sender) and, for the sender side, on that laptop. **Nothing here ran on a
real phone.** The emulator's H.264 decoder (`c2.goldfish.h264.decoder`) hands the work
to the host, so its timings say nothing about a phone's `MediaCodec`.

### 17.1 The libwebrtc dependency (decision 1)

Google no longer publishes a libwebrtc AAR: `org.webrtc:google-webrtc` is absent from
Google's Maven (`https://dl.google.com/android/maven2/org/webrtc/group-index.xml` gives
404) and from Maven Central. Two maintained third-party builds are on Maven Central:

| | `io.github.webrtc-sdk:android` (chosen) | `io.getstream:stream-webrtc-android` |
|---|---|---|
| Publisher | webrtc-sdk (LiveKit's builds), <https://github.com/webrtc-sdk/android> (packaging, MIT), binaries from <https://github.com/webrtc-sdk/webrtc-build>, source fork <https://github.com/webrtc-sdk/webrtc> (BSD-3-Clause, branch `m150_release`) | Stream (GetStream) |
| Latest | `150.7871.10`, 8 Dec 2026 (WebRTC m150) | `1.3.10`, metadata last updated 11 Sep 2025 |
| Licence (POM) | The 3-Clause BSD License | not checked further |

Chosen: **`io.github.webrtc-sdk:android:150.7871.10`**, because it tracks current WebRTC
(m150, released two weeks ago) and its binaries can be traced to a public build. Checks
made on 22 Dec 2026:

- POM (`https://repo1.maven.org/maven2/io/github/webrtc-sdk/android/150.7871.10/android-150.7871.10.pom`):
  packaging `aar`, licence BSD-3-Clause, SCM `github.com/webrtc-sdk/android`.
- SHA-256 of the AAR `a7fce0bd117e52e7dcf5f89a8a706ff4b7c03fb54f496fb404a03f87b215e343`,
  equal to Central's `.sha256` file.
- PGP: `gpg --verify` of `android-150.7871.10.aar.asc` gives **Good signature** from key
  `E65B D435 1D0F F0EF 9C0C 15FF 3CCB D94F 6FC0 F446` ("dliu1030 <dl@watercooler.fm>",
  fetched from keys.openpgp.org). The key is not certified by anyone we trust, so this
  proves the file is what that key signed, not who holds the key.
- Provenance: the four `libjingle_peerconnection_so.so` files in the Maven AAR are
  **byte-identical** to those in `libwebrtc.aar` of the GitHub release
  `webrtc-sdk/webrtc-build` `m150.7871.10` (release asset digest
  `sha256:f6cdb0a6...e257`). Only `classes.jar` differs: the packaging repo's
  `downloadAar.sh` re-stamps the classes from Java 21 (class version 65) to Java 17 (61)
  with `tools/downgrade_class_version.py`; we confirmed the version difference with `javap -v`.
- The "sources" jar on Central is an empty 206-byte placeholder; the source is the
  BSD-3 fork above. Building it ourselves (Chromium's `gn`/`ninja`, hours, tens of GB)
  was not tried; that is what F-Droid would need (section 10).
- Size: AAR 49.3 MB. Native library per ABI: arm64-v8a 12.3 MB, armeabi-v7a 6.8 MB,
  x86_64 16.2 MB, x86 12.8 MB (uncompressed, from `unzip -l`); `classes.jar` 1.1 MB. The
  APK grows by about one ABI's library (compressed in the APK, not measured) when split
  per ABI. The core-media test APK with all four ABIs is 49.8 MB.
- Manifest: `minSdkVersion 21`, **no permissions**. libwebrtc does need
  `ACCESS_NETWORK_STATE`: without it the process aborts the moment a connection starts
  (`jvm.cc:81 Check failed: false` after a `SecurityException` in
  `NetworkMonitorAutoDetect`, seen on the emulator). `core-media`'s manifest declares
  `INTERNET` and `ACCESS_NETWORK_STATE`, both normal permissions.
- It contains `org.webrtc.ScreenCapturerAndroid`, which refers to
  `android.media.projection.MediaProjection`. The board's `verifyBoard*NoCapture` check
  scans the dex for that type, so **adding `core-media` to the board build as it is will
  fail that check** (in debug, where nothing is shrunk). Wiring the board needs R8 to
  drop the class (and the check to run on the shrunk dex), or the check to tell a
  library class that is never called from our own code. Owner decision; not done here.

GStreamer for Android (option B) was not tried: libwebrtc answered our sender's offer
(below), which was the condition for keeping A.

### 17.2 What was built

- `android/core-media` (Android library, needs the SDK; included only when an SDK is
  found, like `:app`). `MediaEngine` (factory, EGL context, default decoder factory:
  `MediaCodec` hardware, then platform software). `ReceiverMedia`: the answerer for one
  admitted sender, fed `SignalingMessage`s from `ReceiverSession.onSessionMessage` and
  answering through a `(SignalingMessage) -> Unit`; codec preferences limit video to
  H.264 (+ its rtx) and sound to Opus; the answer is then checked by
  `SdpCodecs.answerProblem` (core-protocol, pure, JVM-tested) and never sent if it fails;
  remote candidates that arrive before the offer is applied are held; local candidates
  outside the wire limits are not sent; video goes to any `VideoSink` (a
  `SurfaceViewRenderer` in the app, using `MediaEngine.eglBase`); `stats()` gives codec,
  decoder, frames decoded/dropped, fps, decode time per frame, size, bitrate. No STUN or
  TURN. It logs states and sizes only.
- `crates/media/openplay-pipeline/examples/offer_to_android.rs`: the sender's **own**
  pipeline (`SenderPipeline::with_source`, x264, 1280x720 at 30 fps from `videotestsrc`,
  4 Mbit/s), the "Share computer sound" branch (silent `audiotestsrc`, Opus) and the base
  data channel, offering exactly as `casting/openplay/session.rs` does, speaking
  `SignalingMessage` JSON lines over loopback TCP (no TLS or gate: a media harness).
- Instrumented tests (`core-media/src/androidTest`, JUnit 3 on the platform runner, no
  AndroidX): `InteropTest` (answers the example's offer; the emulator reaches the
  laptop's loopback at `10.0.2.2`) and `LoopbackTest` (two libwebrtc peers in one process).

### 17.3 Answers

| A0 question (section 13) | Answer | Evidence |
|---|---|---|
| (a) Can libwebrtc answer a real `webrtcbin` offer from the Linux sender, limited to H.264 + Opus, answer under 16 KiB, and show frames? | **Yes on the emulator** (frames decoded; not drawn on screen, see below). Phone: not tried | Offer 2,029 bytes (H.264 pt 96 `profile-level-id=42c015` + rtx 98, Opus 97, data channel; audio and data bundled). Answer **1,493 bytes**, video H.264 96 + rtx 98 with NACK, Opus 97, data channel accepted, `a=setup:active`; passes `validate()` on the sender and the sender applies it. 30 s run: connected 2.6 s after the sender's pipeline started (2.76 s after the phone side opened the TCP link); **first decoded frame 2.56 s after the offer arrived**; 903 frames decoded at 1280x720, **30 fps** steady (sender sent 951), 44 dropped, 0 packets lost; decode time 40 ms/frame as libwebrtc counts it (goldfish decoder on the host; not a phone number); test process CPU 14 % of one emulated core while receiving; decoder `c2.goldfish.h264.decoder`; Opus arrived (silent, so 5 kB); video bitrate 175 kbit/s, because the moving-ball test picture compresses that far, not a load test |
| (b) JNI pairing on Android | not this slice (#184/#187) | |
| (c) APK size per ABI with and without libwebrtc | Partly: libwebrtc adds 6.8 to 16.2 MB of native code per ABI uncompressed (table above); the per-ABI APK delta was not measured | |
| (d) `NsdManager` `fp` | not this slice (#186) | |
| (e) libwebrtc's own offer accepted by our receiver | **Not tried** (needs an H.264 encoder, see below) | |
| (f) `MediaProjection` + `MediaCodec` feeding the offer | **Not tried** | |

Problems found and fixed on the way (each is a real-phone risk too):

1. **No candidates from the phone.** With `GATHER_ONCE`, gathering finished before
   Android's network monitor reported the first network, so the receiver sent **zero**
   candidates and the cast connected only because the emulator's checks created
   peer-reflexive candidates on the sender. `ReceiverMedia` now gathers continually;
   the phone then sends its host candidates (2 on the emulator). The cost: no
   `ice_complete` from the phone, which the sender only logs.
2. **`ACCESS_NETWORK_STATE`** (above): without it, a native abort.
3. The sender's `webrtcbin` ends gathering with an **empty candidate**, which the sender
   forwards and every receiver's `validate()` refuses ("candidate must start with
   candidate:"). The Rust server and core-net drop it and go on, so it is noise, not a
   failure; left as it is (Rust behaviour unchanged by this slice).

What did **not** work on the emulator: `LoopbackTest` fails with "this device's
libwebrtc has no H.264 encoder". The emulator's only H.264 encoder is the software
`c2.android.avc.encoder`, and libwebrtc accepts only hardware encoders by name prefix
(`OMX.qcom.`, `OMX.Exynos.`, `OMX.Intel.`, read from its `HardwareVideoEncoderFactory`);
it has no software H.264 encoder of its own. So libwebrtc *sending* H.264 (questions e
and f, the Android sender) can only be tested on a phone with a listed hardware encoder;
on a phone whose encoder is not listed, the Android sender would have no H.264 at all.
That needs an answer on real devices before slice 5.

### 17.4 What a real phone must still show (#183, #188)

- The same `InteropTest` against the laptop's sender over Wi-Fi (not loopback NAT):
  ICE with the phone's real host candidates, `MediaCodec` hardware decode, real
  first-frame time, fps, decode time and CPU on a mid-range phone at 1080p.
- `LoopbackTest` on a phone with a Qualcomm or Exynos encoder.
- Drawing: frames went to a `VideoSink`, not to a `SurfaceViewRenderer` on screen; the
  app has no video screen yet (#188 needs `ReceiverSession` → `ReceiverMedia` wiring, the
  video view, and the board-check decision in 17.1).
- The full path through the TLS signaling server and the gate, with the real Linux
  sender casting a screen (tier 4).

Reproduce: `crates/media/openplay-pipeline/examples/offer_to_android.rs` (its doc
comment) on the computer, then the `am instrument` line in `InteropTest`'s doc comment.
