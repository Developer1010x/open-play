# Shared wire and pairing vectors

These JSON files are the answers that the Rust code gives today and that any
other implementation of OpenPlay must also give. The first such implementation is
the Android app (`docs/android-receiver-design.md`, sections 6 and 12). **The
Kotlin JVM unit tests must replay every file here**: parse each input, run it
through the Kotlin code, and compare the result with the one recorded.

The Rust tests write the files. Never edit them by hand.

| File | Written by | What it holds |
|---|---|---|
| `protocol/messages.json` | `crates/core/openplay-protocol/tests/fixtures.rs` | Every `SignalingMessage` variant and every reason or action value, as the exact text Rust sends (`wire`). Each one must parse back to the same message and pass `validate()`. `sdp_offer_string_escaping` pins serde_json's string escaping (see below). |
| `protocol/inputs.json` | the same file | Raw WebSocket text. `expect` is `refused` or `accepted`. A refused input is dropped with no reply: `refused_by` is `parse` (the JSON shape is wrong) or `validate` (a limit is broken, with Rust's `error`). An accepted input is `read_as` the canonical wire text. `receiver_reply` is what the receiver answers by itself, and `receiver_reply_when` says when (see below). Also pins serde_json's edge cases: duplicate keys, enum values as an index or null, `-0`/`1.0`/`1e3` for integers, `null` for a defaulted bool, a lone surrogate escape. |
| `protocol/check_name.json` | the same file | `check_name("display_name", input)` with `ok` and `error`. `chars` (code points) is the length that counts, not `utf16_units`. Every entry of `is_hidden_or_misleading` is covered at both ends of its range. |
| `crypto/code_exchange.json` | `crates/core/openplay-crypto/src/pairing/fixtures.rs` | SPAKE2 code exchanges with fixed randomness: the code, the fingerprint each side was given, both messages (`receiver_pub_ecdh`, `sender_pub_ecdh`), both keys, `pin_proof`, `confirm`, whether each side accepts the other's proof, the `remembered_secret`, how `verify` reads damaged proofs, and peer messages that `finish` must refuse. Cases: the right code, a code with leading zeros, a wrong code, and the right code over a relay's certificate. |
| `crypto/certificate_fingerprint.json` | `crates/core/openplay-crypto/tests/fingerprint_fixtures.rs` | `certificate_fingerprint`: SHA-256 of DER bytes as upper-case hex pairs joined by `:` (the `fp` TXT value), with the normalised form. One case is a real `CertificateManager` certificate (public part only, PEM). A certificate cannot be made again from a seed, so the compare run recomputes the fingerprint of the saved certificate instead of a fresh one. Replayed by `android/core-net` (`ReceiverIdentityTest`). |
| `crypto/remembered.json` | the same file | A remembered device: the secret, both nonces, both `auth_proof`s, and the checks that must pass or fail (replay, swapped nonces, another certificate, the wrong side). It also holds `sender_id_for` outputs and how a fingerprint is normalised. |
| `abilities/abilities.json` | `crates/abilities/openplay-abilities/tests/fixtures.rs` | Every `Ability` in declaration order with its wire name, whether it `allows_always`, and its `prompt_text`; the `Scope` names and the default; names that are not an ability; and the full prompt sentence for several display names. Replayed by `android/core-abilities` (`AbilityFixturesTest`). |
| `abilities/grants.json` | the same file | The grant and prompt decision table: scripted steps (`request`, `decide` naming the step whose prompt it answers, `withdraw`, `stop`, `end_session`, `forget_device`, `remember`/`unremember` a device, `is_granted`) run through the real `Abilities`. After each step: `expect` (the result, with Rust's error text for an invalid name), the open `prompt` and every grant in Rust's order. A port must give the same three after every step. |
| `links/clipboard.json` | `crates/abilities/openplay-abilities/tests/links_fixtures.rs` | Shared Clipboard on the `clipboard` data channel: the frames a `ClipboardLink` writes for an item (or the `Refused` reason, for every mode, mime type, secret marker and size edge), what it makes of each frame it is given (text, refused, or close the channel, for every malformed start frame), the echo rule, and `SourceHints::from_mime_entries`. Replayed by `android/core-links` (`ClipboardFixturesTest`). |
| `links/files_frames.json` | the same file | Quick Send frames on the `files` channel: every control written byte for byte, and `Frame::decode` of good and bad frames (JSON edge cases: repeated or unknown keys, numbers out of range, `-0`, floats, escapes, nesting, checksums), with the `FrameError`. |
| `links/file_names.json` | the same file | `sanitize_file_name` (path traversal, hidden characters, Windows names, our own temporary names, lengths in bytes) and `QuickSend::offer` with the default limits (count, total size, depth, path length, the prompt text). |
| `links/files_transfer.json` | the same file | Whole transfers between a real `Sender` and a real `Receiver`, every frame both ways and the files saved, and receiver scripts with frames a well-behaved sender never sends. |
| `links/files_blocks.json` | the same file | Quick Send compression: what a compressing `Sender` writes for one small block and what a `Receiver` does with it. Not read by Kotlin until B17. |
| `links/pickup.json` | `crates/abilities/openplay-abilities/tests/pickup_fixtures.rs` | Pick Up: `validate_link` for 210 inputs (benign, hostile schemes, IDN and punycode, IP literals, `@` tricks, backslashes, hidden characters, percent-encoding, lengths), each `ok` with the normalised url, shown host, `is_idn` and `is_local`, or the `error`; and scripted runs of `LinkPrompt` with real `link` grants. Replayed by `android/core-links` (`PickUpFixturesTest`), which may refuse more than Rust only for the cases it lists by name. |
| `discovery/txt_record.json` | `crates/apps/openplay-receiver/src/net/tests.rs` (`txt_record_fixtures`) | The mDNS service type, default port and the receiver's TXT record (`txt_record`, then `TxtRecord::to_properties`, keys in order) for several names, ports and frame rates. Replayed by `android/core-net` (`ReceiverTxtFixturesTest`); the Android advertiser sends exactly these keys. |
| `notices/sanitize.json` | `crates/abilities/openplay-abilities/tests/notice_fixtures.rs` | Notice Sync's `sanitize`: an untrusted notice in, the cleaned notice (`expect: ok`) or the refusal (`kind`, `field`) out, with every limit. Rust also checks that cleaning a cleaned notice changes nothing. Replayed by `android/core-notices` (`NoticeFixturesTest`). These pin rules; `notices/wire.json` pins the bytes. |
| `notices/sync.json` | the same file | Scripted runs of `NoticeSync::handle` for one device: `grant`, `revoke`, `allow`, `disallow`, `post` (at a clock time) and `withdraw`, each with Rust's result. |
| `input/limits.json` | `crates/abilities/openplay-abilities/tests/input_fixtures.rs` | Touch control (#199): every limit the receiving host enforces (`MAX_HELD`, budgets, clamps, the button range) and the `InputConfig` defaults (watchdog, idle, start timeout), with `check_button` at each edge, unsigned codes included. Replayed by `android/core-input` (`InputFixturesTest`). These pin rules; `input/wire.json` pins the bytes. |
| `input/sender.json` | the same file | Scripted runs of the real `SenderInput`: `arm` (with the ability and whether the proof was verified), `begin_capture`, `capture` of an event and `release`, each with Rust's result and the state after it. Pins the release order (keys before buttons, each by unsigned code) and the `MAX_HELD` cap. Events are written as `{"kind", ...}`, a test notation. |
| `input/wire.json` | `crates/abilities/openplay-abilities/tests/input_fixtures.rs` (`input_wire_fixtures`) | The `input` data channel's bytes: each event, heartbeat and release-all as the sender writes it (`wire`, hex) or why it cannot (`error`: a code over `u16`, a NaN or infinite delta, written as the strings `"NaN"`, `"Infinity"`, `"-Infinity"`), with clamping and rounding half away from zero at every edge; what the computer's reader makes of good and hostile messages; and the heartbeat count over fixed windows. Replayed by `android/core-input` (`InputWireFixturesTest`), byte for byte. |
| `camera/params.json` | `crates/abilities/openplay-abilities/tests/camera_fixtures.rs` | Camera Link's `StreamParams::new`: codec, size, frame rate and bit rate at and around every limit, `ok` or the refused rule (`error`) with Rust's message, and the limits. Replayed by `android/core-camera` (`CameraFixturesTest`). These pin rules; `camera/wire.json` pins the bytes. |
| `camera/frames.json` | the same file | `FrameQueue` scripts (push, pop, clear, with the counters after each) and `Watchdog` scripts (`admit` results, `is_stalled`, the refusal counters and `is_misbehaving`), with the default `WatchdogConfig`. |
| `camera/session.json` | the same file | Scripted runs of the real `CameraLink` with a `FakeCamera` (`ask`, `decide` naming the step whose prompt it answers, `start`, `frame`, `pump`, `tick`, `stop`, `end_session`, `revoke`, another ability's prompt, a leftover grant), with the result and, after each step, the state, the indicator, both phones' grants, the open prompt, the camera and the queue counters. |
| `camera/wire.json` | the same file (`camera_wire_fixtures`) | The `camera` data channel's bytes: start for several parameter sets, every stop code, and the messages of frames of many sizes (`wire` for small ones; for large ones the count, the lengths and `sha256`). Frame bytes are the pattern `i % 251`; `sha256` is SHA-256 over the messages, each preceded by its length as a big-endian `u32`. Scripts of messages fed to one computer-side reader (`frame_data_of: n` stands for the data messages of an `n`-byte frame; `repeat`/`length` for one long message), with each result, and what the phone makes of the computer's messages. Replayed by `android/core-camera` (`CameraWireFixturesTest`). |
| `notices/wire.json` | `crates/abilities/openplay-abilities/tests/notice_fixtures.rs` (`notice_wire_fixtures`) | The `notices` data channel's bytes: raw notices, cleaned by `sanitize`, then written as posts; withdraw messages (`null` for an id too long); what the computer's reader makes of good and hostile messages (cut short, extra bytes, bad UTF-8, over 4096 bytes); and the message count over fixed windows. `posted_at_ms` is a `u64`. Replayed by `android/core-notices` (`NoticeWireFixturesTest`). |
| `bitrate/trace.csv` | `crates/media/openplay-pipeline/src/bitrate.rs` | Network samples of five made-up links and what `BitrateController` answers to each (`-`, or the new target in kbps and its reason). Replayed by `android/core-protocol` (`BitrateControllerTest`). |
| `drawing/board.json` | `crates/apps/openplay-receiver/src/window/annotate/fixtures.rs` | Presenter drawing's `Board`: the limits, the pens' names and colours, and scripted runs (`stroke`, `pointer`, `set_drawing`, `set_pen`, `set_tidy`, `set_spotlight`, `undo`, `clear`, `retain`, `end_stroke_unless_shown`) with the whole state after each step (`final` only for the long scripts about the caps): drawing, pen, tidy, spotlight, the stroke in progress, history, and every stroke's colour, points (0..1 across the picture) and arrowhead. Replayed by `android/core-drawing` (`DrawingFixturesTest`). Drawing is local only, so these pin rules, not bytes. |
| `drawing/tidy.json` | the same file | Strokes in pixels and what `tidy::recognise` makes of them: a line, an arrow, a rectangle, an ellipse with its outline, or `null` (kept as drawn). Compared within 0.01 px, since `hypot`, `sin` and `cos` may differ in the last bit between Rust and the JVM. |
| `drawing/mapping.json` | the same file | `layout::picture_rect` (area, image size, pixels per point: the letterboxed picture on whole pixels) and `normalise`/`denormalise` between screen and picture. Compared exactly. |
| `captions/text.json` | `crates/media/openplay-captions/tests/fixtures.rs` | Live captions' `sanitise_caption`: raw model text and limits in, the lines shown (or `null`) out; covers every White_Space code point, hidden and bidi characters, astral characters counted once, hard splits and the work bound. Replayed by `android/core-captions` (`CaptionFixturesTest`). Captions never leave the device, so these pin rules, not bytes. |
| `captions/commit.json` | the same file | Scripted runs of `Committer::commit` and `reset`, with what each call treats as new (overlap rule, case folding, what counts as a letter or digit, the 40-word tail). |
| `captions/queue.json` | the same file | `AudioQueue` scripts (push, pop, drop_oldest, with every counter after each step) and `is_silent` cases. |
| `reach/ids.json` | `crates/net/openplay-reach/src/id/fixtures.rs` | Reach IDs: 48 fixed sets of values with `to_text()`, and `ReachId::from_str` of typed text (case, dashes, every kind of Unicode white space Rust skips, O/I/L, wrong check characters, swaps, non-ASCII look-alikes), `ok` or Rust's `error`. Replayed by `android/core-reach` (`ReachFixturesTest`). |
| `reach/messages.json` | the same file | The relay's control messages: each `RelayMessage` as Rust writes it, how serde reads 57 inputs (unknown and repeated fields, the array form, `{"no":null}`, numbers out of range, trailing text), the paths and limits, and the sender's `ConnectRequest`. |
| `reach/addresses.json` | the same file | `RelayAddress::from_str` of what a user types: the address shown, or Rust's error. A port may refuse more only for inputs it names. |
| `reach/gate.json` | `crates/apps/openplay-receiver/src/net/tests.rs` (`reach_gate_fixtures`) | The receiver gate's rules for a sender that came through a relay (`via_relay`): scripts (`request`, `decide`, `code`, `auth`, `reach` on or off) run on the real `SessionLoop`, with after each step the replies sent (type and reason), the connections closed, the screen, the senders on screen and how many devices are remembered. Replayed by `android/core-protocol` (`ReachGateFixturesTest`). |
| `reach/backoff.json` | `crates/apps/openplay-receiver/src/net/reach/tests.rs` (`reach_backoff_fixtures`) | The receiver's waits between two Reach IDs (`TIMING`, `Backoff`). Replayed by `android/core-reach` (`ReachBackoffFixturesTest`). |

## Regenerate

```sh
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-protocol fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-crypto fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test links_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test pickup_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test input_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test camera_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test notice_fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-receiver fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-reach fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-captions --test fixtures
OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-pipeline --lib bitrate
```

Without the variable the same tests compare. They fail, and print the command
above, whenever `message.rs`, `pairing.rs`, the abilities' `ability.rs`/`grants.rs` or `PROTOCOL_VERSION` changes what
Rust does. Then:

1. Read the diff of the JSON. It is the change in behaviour that the Kotlin port
   now has to copy.
2. Commit the new files in the same PR as the code change
   (`docs/android-receiver-design.md`, "Process rule").

A new `SignalingMessage` variant, reject reason, bitrate or end reason, or
ability action does not compile until `tests/fixtures.rs` gives it a vector
(the matches there have no `_` arm).

## Reading the vectors

- **Compare JSON values, not strings,** except where a field is itself wire text
  (`wire`, `read_as`, `receiver_reply`). Those strings are exactly what Rust puts
  on the wire. Kotlin may order the keys differently, so compare them parsed.
- **SPAKE2 randomness.** Each side draws 64 bytes (`rng_bytes`) and reduces them
  modulo the Ed25519 group order, read little-endian, to get its scalar. This is
  what `curve25519-dalek`'s `Scalar::random` does. The seeds are those of Rust's
  `StdRng`; a port only needs `rng_bytes`. The sender is SPAKE2 side A, the
  receiver side B. The identities are `openplay-sender` and
  `openplay-receiver:<normalised fingerprint>`. The messages are 33 bytes: the
  side byte (`0x41` or `0x42`) followed by the point.
- **Keys in these files are test values**, made from fixed seeds. Never use them
  as real secrets.
- **One guess per Allow is not in these files.** The receiver uses up the
  exchange on the first `pairing_response` and answers `wrong_code`
  (`crates/apps/openplay-receiver/src/net/gate.rs`, `handle_code_answer`).
  The Kotlin gate must do the same. Test that in the gate's own tests.
- **Fingerprint normalisation** keeps only hex digits, in lower case. So
  `xyz:12` becomes `12`. That is Rust's behaviour, and it is recorded on purpose.
- **Bytes in `links/`** are lower-case hex, or `{"prefix", "repeat", "length"}`
  for long runs: `prefix`, then `length` bytes of `repeat` over and over.
- **Hex case.** Rust writes lower case. `verify` and `verify_auth_proof` accept
  either case for the proof, but the remembered *secret* is used as raw key bytes
  of its hex text, so an upper-case secret is a different key.

- **When `receiver_reply` applies** (`receiver_reply_when`):
  - `before_allow`: the gate's own checks on a `session_request`, made before any
    prompt: `version_mismatch`, then `no_compatible_codecs`
    (`crates/apps/openplay-receiver/src/net/gate.rs:21-40`).
  - `after_admit`: an ability `request` for a kind the receiver lacks is
    answered `deny`/`unsupported`, but only on a connection whose session was
    admitted. On any other connection **every** ability message is ignored with
    no reply, so a stranger cannot learn what the receiver can do
    (`crates/apps/openplay-receiver/src/net/files.rs`, `handle_ability`). A
    request for a kind it has, such as `files`, follows that ability's own
    rules, so it has no fixed reply here, and `grant`, `deny`, `stop` and
    unknown actions are never answered.
- **String escaping on output** (`messages.json`, `sdp_offer_string_escaping`):
  serde_json writes `\"`, `\\`, `\n`, `\t` (and `\r`, `\b`, `\f`), other C0
  controls as lower-case `\u00XX` (`\u001f`, `\u0000`), and leaves DEL (0x7F),
  U+0085, U+2028 and `/` raw. A receiver must accept any valid escaping. This
  matters only if a port compares `wire` byte for byte.

## Known Rust leniency that Kotlin need not copy

Cases whose name ends in `_rust_quirk` are inputs serde accepts that no OpenPlay
build sends. A Kotlin receiver that refuses them loses nothing, so its test may
skip them **by that suffix**. Every other case must match.

- `array_form_rust_quirk`: an internally tagged enum read from a JSON array
  (`["ping",1]` is `ping` with `timestamp_ms: 1`).
- `enum_action_as_index_rust_quirk`: `"action":1` reads as `grant` (serde
  accepts a variant index there). An index for a plain enum such as
  `session_end`'s `reason` is refused (`enum_reason_as_index`), and that one
  must match.
- `struct_as_array_rust_quirk`: a struct read from an array of its fields in
  order (`"capabilities":[["h264"],[],null,null,true]`).

## Not covered here (UNKNOWN or out of scope)

- The sender's display-name cleaner (`sanitise_display_name` in
  `crates/apps/openplay-sender/src/casting/openplay/identity.rs`) is not part of
  the wire and has no vectors. The Android sender (slice 5) will need them, and
  they belong to that slice.
- The SDP that libwebrtc produces, and whether it fits in 16 KiB, is UNKNOWN
  until slice 0.
