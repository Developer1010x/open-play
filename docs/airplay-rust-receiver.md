# OpenPlay's own AirPlay receiver, in Rust

**Status: being built. One real Apple device has paired and mirrored through it, on
Android (25 December 2026, below); never on the desktop receiver.** This is the plan for
the crate `openplay-airplay-rx` and the record of what is done. Decision:
[crypto.md](crypto.md), "Revised 22 December 2026". Protocol notes:
[airplay-receiver-design.md](airplay-receiver-design.md). How UxPlay is wired
today, and the security fixes this port must keep:
[uxplay-wiring.md](uxplay-wiring.md).

## Why

UxPlay works, but it is a separate program with its own window and its own PIN.
An iPhone cast never passes OpenPlay's Allow screen, and its video cannot be
drawn in OpenPlay's window. So OpenPlay gets its own receiver: a Rust port of
UxPlay 1.73.7 (GPL-3.0, by its authors; credits in `third_party/README.md` and
the crate README), FairPlay included, behind the same Allow gate as OpenPlay
senders.

## Architecture

```
iPhone ──TCP 7000── rtsp::server ── conn::Connection (one per TCP connection)
                        │               ├─ handlers: /info, /pair-*, /fp-setup,
                        │               │  SETUP, RECORD, GET/SET_PARAMETER,
                        │               │  /feedback, FLUSH, TEARDOWN, OPTIONS
                        │               ├─ pairing::Session (pair-setup-pin,
                        │               │  pair-verify)        ── crate gate::Admission
                        │               └─ fairplay::FairPlay  (fp-setup, key)
                        │
                        ├─ mirror::listen (TCP data port, one stream)
                        │     header ─ decrypt (AES-128-CTR) ─ SPS/PPS ─ Annex B
                        │     └─► VideoSink (H.264 access units, channel)
                        └─ ntp::client (UDP, asks the iPhone's timing port)
```

Nothing here touches the screen: the crate hands out H.264 access units and
events, and asks a caller-supplied `Admission` whether a device may pair. The
receiver app decides, with Allow and the code, and paints the video.

## Module map, C to Rust

| UxPlay C (`third_party/uxplay/lib/`) | Rust (`crates/protocols/openplay-airplay-rx/src/`) | Notes |
|---|---|---|
| `playfair/*.c`, `fairplay_playfair.c` | `fairplay/` (`playfair.rs`, `garble.rs`, `md5.rs`, `sap_hash.rs`, `tables.rs`, `mod.rs`) | Tables extracted by `scripts/gen-playfair-tables` from the C source, never typed |
| `pairing.c`, `srp.c` (SRP-6a, SHA-1, 2048-bit, Apple variant), `crypto.c` | `pairing/` (`srp.rs`, `verify.rs`, `pin.rs`) | RustCrypto (`sha2`, `sha1`, `aes`, `ctr`, `aes-gcm`), dalek (`x25519`, `ed25519`) |
| `raop.c`, `raop_handlers.h`, `httpd.c`, `http_request.c`, `http_response.c` | `rtsp/` (`request.rs`, `response.rs`, `server.rs`, `handlers.rs`) | Bounded parser, no llhttp |
| `raop_rtp_mirror.c`, `mirror_buffer.c` | `mirror/` (`header.rs`, `cipher.rs`, `stream.rs`) | Same keystream as the C, continuous across packets |
| `raop_ntp.c` | `ntp.rs` | Client side: asks the sender's timing port |
| `dnssd.c` | `advertise.rs` (TXT records) | Through `mdns-sd`, like `openplay-discovery` |
| `renderers/` | not ported | Video goes to `openplay-pipeline`, painted by the receiver window |
| `raop_rtp.c`, `raop_buffer.c`, ALAC/AAC-ELD | not yet | Audio, see "Not in this round" |
| `airplay_video.c` (HLS) | not ported | YouTube-style URL casting, out of scope |

## Security model (what must hold)

- **The Allow gate is the whole model.** A device pairs only after `Admission`
  says yes. `Admission` is implemented by the receiver with Allow and then a
  code (4 digits for Apple devices: the iPhone's AirPlay code field takes 4),
  or Allow and a key remembered from a code pairing. No timeout accepts. A
  second device gets `Busy` while one is on the prompt, the code or the screen.
- **Kept from `patches/uxplay/0003`:** a connection is served only `GET /info`,
  `OPTIONS`, `/pair-pin-start`, `/pair-setup-pin` and `/pair-verify` until it
  has paired; anything else is answered `470` and the connection is closed.
  Legacy `/pair-setup` (no PIN) is never served. Step 3 of pair-setup-pin is
  accepted only straight after a step 2 that passed on the same connection.
  Pair-verify trusts only keys that `Admission` reports as remembered, or a
  key that paired with the code within the last 30 seconds on a connection
  that still holds the gate (an iPhone verifies straight after pairing). An
  unpaired connection never takes the session slot. A failed step 1 (short
  salt or verifier) is retried, not counted as a wrong code.
- **Hostile input everywhere:** RTSP head and body sizes, plist sizes, TLV
  lengths, mirror payload sizes, SPS/PPS lengths and NAL lengths are bounded and
  checked; no `unwrap` on network data; parsers have property-style tests with
  random and truncated input.
- **Nothing secret in logs:** no keys, codes, proofs, salts, device names or
  video bytes. Device names are sanitised by the app, as for OpenPlay senders.
- `openplay-airplay`'s `fairplay.rs` (the sender) stays without callers.

## Verification, not guessing

FairPlay and every constant are checked against UxPlay's own C, compiled into a
test-only helper crate (`tools/uxplay-ref`, `publish = false`, never linked into
a binary):

1. **Tables:** every table the Rust port uses is compared byte for byte with the
   C array of the same name.
2. **Functions:** `garble`, `modified_md5`, `sap_hash`, `generate_key_schedule`,
   `cycle`, `decryptMessage`, `generate_session_key`, `playfair_decrypt`,
   `fairplay_setup` and `fairplay_handshake` run on the same random inputs in C
   and in Rust, thousands of times, and must agree on every byte.
3. **Mutation check:** changing one byte of a ported table, or one operator in
   `garble`, must make a test fail (run by hand, recorded below).
4. **Pairing:** the SRP-6a server, the pair-setup-pin key derivation and GCM,
   pair-verify's key derivation, signature and AES-CTR, the SETUP key hash and
   the mirror stream key are checked against `pairing.c`, `srp.c`, `crypto.c`
   and `mirror_buffer.c` where OpenSSL headers are found (the C needs them).
   SRP's `k`, `x`, `v`, `A`, `B`, `u` and premaster secret are also checked
   against RFC 5054 Appendix B (`rfc5054_appendix_b_known_answers`, values
   extracted from the RFC text by script, with Appendix A's 1024-bit group),
   always. Appendix B has no vectors for what Apple's variant does after the
   premaster secret (the 40-byte session key, the proof `M`): those, and the
   pair-setup and pair-verify labels, are covered only by the comparisons with
   the C. Appendix B's `A` is a full 1024 bits, so it cannot catch a missing
   pad of `A` in `u`; the C comparison does.
5. **Loopback:** a test AirPlay client in the test suite drives the server
   through pin pairing, pair-verify, fp-setup and SETUP, then sends an
   encrypted mirror stream; the receiver must hand back the exact access units.

The harness is not built on Windows, and its OpenSSL part only where
pkg-config finds OpenSSL. Where a part is missing, its tests print SKIPPED and
**pass**, so a local run without OpenSSL proves nothing about the labels,
the mirror key strings or Apple's SRP steps. CI's Linux test job installs
OpenSSL (`.github/actions/linux-deps`) and sets `UXPLAY_REF_REQUIRED=1`, which
makes a missing part a panic, so there the comparisons always run. Set it
yourself to be sure a local run compared with the C.

## Phases

1. Crate skeleton, workspace entry, docs.
2. FairPlay, differential-tested.
3. Pairing (server side), differential and known-answer tested.
4. RTSP server and handlers, with the 0003 rules and hostile-input tests.
5. Mirror stream: decrypt, SPS/PPS, Annex B access units; NTP client.
6. mDNS advertisement of `_airplay._tcp` and `_raop._tcp`.
7. Playback through `openplay-pipeline` (appsrc, H.264 decoder, the window).
8. Wiring into `openplay-receiver` behind "Receive from Apple devices",
   replacing the UxPlay process, behind Allow.

## "More efficient", measured by

UxPlay's lag on the test laptop (16 Dec 2026, about 15 video packets a second
and repeated `qos` warnings from `xvimagesink`) points at the render path, not
the network. The Rust receiver is measured by:

- **Glass-to-glass latency:** a millisecond clock on the iPhone filmed beside
  the receiver's screen, median of 20 frames, UxPlay versus OpenPlay on the same
  laptop and network.
- **Frames shown per second and frames dropped:** counted at the decoder output
  (`openplay-pipeline` stats), over a 60-second cast of a 60 fps animation.
- **Receive-path cost:** time from the last byte of a mirror packet to the
  access unit leaving the crate, measured in the loopback test (no copies beyond
  one decrypt in place; no per-packet allocation for the header).

Design choices aimed at those numbers: frames are shown as they arrive (no
clock-synchronised wait for video-only casts: UxPlay's video sink runs with
`sync=true` by default, `video_sync = true` in `uxplay.cpp` and
`renderers/video_renderer.c`), decryption in place, one allocation per access
unit, and a decoder with `max-lateness` off and no `qos` dropping in the window
pipeline.

## Record

### Slice 2: FairPlay (22 Dec 2026)

`src/fairplay/`: `fairplay_setup`, `fairplay_handshake` and `fairplay_decrypt`
(`fairplay_playfair.c`) and everything `playfair_decrypt` reaches in
`lib/playfair/` (`omg_hax.c`, `hand_garble.c`, `modified_md5.c`,
`sap_hash.c`). Tables: `scripts/gen-playfair-tables` writes `tables.rs` from the
C source; `--check` says whether it is current. Not ported, because nothing
calls them: `decrypt_sap`, `decrypt_key`, `sap_iv`, `sap_key_material`, and the
key schedule `decryptMessage` computes and never uses.

Checked against the C (`cargo test -p openplay-airplay-rx fairplay`, 13 tests;
macOS arm64 with clang and Ubuntu x86_64 with gcc):

| Test | Inputs |
|---|---|
| every table, byte for byte and by `sizeof` | 23 C arrays |
| `garble` | 20,000 random buffer sets (half with sap_hash's real fixed buffers) |
| `modified_md5`, key schedule + `cycle` | 20,000 random inputs each |
| `sap_hash` | 5,000 |
| `decryptMessage` | 4,000, all four modes |
| `generate_session_key`, `playfair_decrypt`, the whole `fairplay_*` session | 1,000 each, all four modes |
| wrong version | refused where the C returns -1 |

Mutation check (by hand, `~/scripts/airplay-rx-mutate.sh`, not committed): one
byte of `TABLE_S2`; two rows of the first permutation swapped; the MD5 message
index; a `sap_hash` offset; a `garble` constant; `garble`'s one unsigned
division done as signed; `weird_rol32` truncated to 8 bits. Every one made a
test fail. Three mutants survived and are equivalent, not gaps: two `garble`
constants whose changed bit is cleared or supplied again later in the same
expression (`& ~buffer3[52]`, and bit 7 of `p | q` reaching the result through
the other half), and `(A*A*A) >> 1` done as an arithmetic shift (only bit 31
differs, and the result is cut to 8 bits).

Where the C trusts its input, the port refuses: a mode byte above 3 (the C
indexes a 4-row table with it), and the key before the handshake.

### Slice 3: pairing (server side)

`src/pairing/`: SRP-6a as UxPlay does it (SHA-1, the 2048-bit group copied from
`srp.c` by `scripts/gen-srp-group`, Apple's 40-byte session key),
pair-setup-pin steps 1 to 3 (AES-128-GCM with a 16-byte nonce), pair-verify
(X25519, Ed25519, AES-128-CTR), and the stream key SETUP derives. Pure
computation: who may pair is decided elsewhere (slice 4). Legacy `/pair-setup`
is not ported.

`tools/uxplay-ref` now also builds UxPlay's `crypto.c`, `srp.c`, `pairing.c` and
`mirror_buffer.c`, unmodified, where pkg-config finds OpenSSL (macOS with
Homebrew's OpenSSL 3; Ubuntu with OpenSSL 3.5.5). Without OpenSSL the
comparisons print SKIPPED and return (or panic with `UXPLAY_REF_REQUIRED=1`).

| Test | What |
|---|---|
| the group | 2048 bits, g = 2, N and (N-1)/2 prime (Miller-Rabin); g^((N-1)/2) = N-1 and g^2 != 1, so g has order N-1 (N = 3 mod 8): a round trip alone passes with a wrong shared N |
| RFC 5054 Appendix B | k, x, v, A, B, u and the premaster secret with the 1024-bit group of Appendix A |
| verifier | the C's `srp_create_salted_verification_key` against ours, at least 50 draws and 2 salts that come back a byte short |
| `B` | `srp_create_server_ephemeral_key` against ours, 100 random `v`, `b` |
| verify | `srp_verifier_new` and `srp_verifier_verify_session` against ours with the same inputs: same `B`, same 40-byte key, same server proof; a wrong code refused by both. 60 runs |
| pair-setup-pin | UxPlay's whole `srp_new_user`, `srp_validate_proof`, `srp_confirm_pair_setup` and ours, each with the same independent client (the client computes `S` from the password, not from the verifier): both answer it, both give back keys the client can open. 20 runs, one with a wrong code |
| pair-verify | UxPlay's `pairing_session_handshake`, `_get_signature`, `_finish` and ours against one client, 50 runs; the C's ECDH secret equals the client's. One flipped bit in step 2 fails in both, 20 runs |
| refusals | steps out of order (step 3 after step 1 with the all-zero key unpatched UxPlay would have used; after a wrong code; twice); a bad tag uses up the attempt; user names over 24 bytes or with a NUL; `A` of 0, N, N with a leading zero, 257 and 4096 bytes; a 64-byte proof; low-order X25519 points (UxPlay carries on with them; we refuse); a borrowed Ed25519 key; pair-verify bodies of every length 0 to 199 |

Mutation check: Apple's second key counter (`00000001` to `00000002`); `u`
without padding; the salt hashed as 16 raw bytes (survived at first, because
the C never returns a salt with a zero top byte, only a shorter one; the test
now keeps drawing until it has seen short salts, and kills it); the GCM IV
counted up in the wrong byte, or not counted up the second time; the
pair-setup key label; the pair-verify IV label; pair-verify's signed message
in the wrong order. Every one made a test fail.

Run time: `num-bigint` is compiled with `opt-level = 3` in dev builds (root
`Cargo.toml`); unoptimised, single pairing tests took 40 to 60 seconds.

### Slice 5 (first half): the mirror stream

`src/mirror.rs`: the 128-byte header (payload length refused over 8 MiB before
anything is allocated), the video key stream, H.264 SPS and PPS out of the
codec packet, length prefixes rewritten to start codes in place, SPS and PPS
put in front of the next frame with the same timestamp, pause and resume.
HEVC is refused: we do not offer it (no `-h265` feature bit).

UxPlay's `mirror_buffer_decrypt` holds back the tail of a partial AES block
from one packet to the next; that adds up to one continuous AES-128-CTR key
stream, which is what the port uses. `decrypt_matches_the_c` checks it: 40
keys, 50 packets each of random size (16 to 5,000 bytes), byte for byte with
the C. A frame that does not parse is dropped (UxPlay passes it on marked bad)
but still decrypted, so the key stream stays in step.

Where the C reads past its buffer and the port refuses: an SPS or PPS length
beyond the payload (`short` in the C, so also negative), a zero-length NAL unit
at the end of a payload, a payload shorter than the bytes held back.
`hostile_payloads_never_panic` feeds 20,000 random payloads to every parser.

Mutation check: the IV label; the PPS length offset; the SPS and PPS prepended
whatever their timestamp; the zero-length check (survived until
`empty_and_truncated_units_are_refused` was added). Each made a test fail.

Not yet: the NTP client that maps the sender's clock to ours (UxPlay's
`raop_ntp.c`); it needs the socket layer (slice 4).

### Slice 4: RTSP server, handlers and the gate

`src/rtsp.rs` (bounded requests), `src/bplist.rs` (binary plists walked before
parsing: a container referred to twice, nesting past 8, more than 4,096
objects or 256 KiB expanded are refused, which stops a few-hundred-byte plist
expanding to millions of objects), `src/gate.rs` (the `Admission` trait the
app implements), `src/conn.rs` (the handlers of `raop_handlers.h`, no I/O),
`src/txt.rs` (TXT records and `/info` values; `FEATURES` checked against the
feature bits `uxplay.cpp` sets, read from its source), `src/server.rs`
(tokio: control port, per-cast ports, the mirror stream into a `VideoSink`).

How a new iPhone gets in: pair-verify with an unknown key gets an empty 200
(as UxPlay), the phone asks `/pair-pin-start`, the receiver answers at once and
shows Allow; on Allow it shows a 4-digit code; the phone's pair-setup-pin
steps must use it; one guess, then the attempt is over. A remembered phone
proves its key with pair-verify, and the reply to step 2 waits for Allow. The
iPhone's own timeout while it waits is unknown (not tested with a device).

`conn_tests.rs` drives a test device through each path: new device, wrong
code, Deny, no answer, a second device (409, and it cannot clear the first's
prompt), a remembered device (Allow still asked, Deny refused), a fresh key
trying to take the gate from another device, every non-pairing request
unverified (470 and closed), and 6,000 random requests in random states.
`server_tests.rs` runs a whole cast over loopback TCP: Allow, code, pairing,
pair-verify, FairPlay, SETUP, a codec packet and an encrypted frame, and the
sink gets the Annex B access unit; plus the connection limit and garbage on
the control port.

Mutation check of the gate: the unverified-request rule, Deny, releasing the
gate on a failed attempt, the transfer rule for a fresh key, the remembered
lookup, and the busy check. Each made a test fail.

### Slice 6: mDNS

`src/advertise.rs` registers `_airplay._tcp` and `_raop._tcp` on the control
port. Interfaces are not filtered (openplay-discovery leaves Docker bridges
out; this does not yet).

### Where this stops (22 Dec 2026)

Done and tested without an Apple device: slices 1 to 6, and the mirror half of
5. Not done:

- **NTP client** (UxPlay's `raop_ntp.c`): not needed for showing frames as
  they arrive; needed if audio is ever played in sync.
- **Audio** (type 96 streams): ports are opened and packets dropped.
- **Slice 7, playback through `openplay-pipeline`**: `VideoSink` receives
  Annex B access units; an appsrc, H.264 decoder and the window are not built.
- **Slice 8, wiring into `openplay-receiver`**: the receiver still starts the
  UxPlay process (`docs/uxplay-wiring.md`); `Admission` has no implementation
  in the app yet, and remembered Apple devices have no file of their own.
- **HEVC**, and Bluetooth LE discovery `/info`.
- **No Apple device has connected to any of this.**
- **Follow-ups from the consent re-review (low, not blocking):** a prompt or
  code can stay on screen when the same device pairs on connection A, asks
  again on A with `/pair-pin-start` within 30 s, then pair-verifies on B
  (`transfer` moves the gate, and `release(A)` no longer owns it, so it never
  calls `clear(A)`). The leftover prompt is inert (`decided` and
  `pair_setup_pin` need `owns`). Fix: clear `fresh` in `pin_start`, or
  `clear(from)` in `transfer`. Also, the app's `Admission::clear` is called
  with the gate locked, so it must post to the UI thread and never call back
  into `Gate`. And an iPhone that closes the pairing connection before it
  pair-verifies on a new one is asked for the code again; whether real
  iPhones do that is unknown.

### First cast from a real Apple device (25 Dec 2026)

Through the Android app (`openplay-airplay-rx-jni`, the board build on a Lenovo
TB-X304L, Android 8.1). Log and notes: `docs/evidence/android-airplay/`.

- **A bug only a real device could show.** The device sends `GET /info`,
  `POST /pair-pin-start`, and closes that connection within milliseconds; the
  typed code arrives on a new connection. The gate tied the prompt and the code
  to the asking connection, so both were taken down at once. Now a new device's
  attempt belongs to the device (`gate.rs`, `Attempt`): it waits while the
  person decides and reads the code, the next connection from the same address
  takes it over, and it ends on Deny, on a wrong code (still one guess per
  Allow), when the device asks again, or after `ATTEMPT_LIFE` (120 s) unanswered
  or unused. A timer only ever takes a prompt down. Six tests replay the
  device's pattern (`conn_tests.rs`, "What a real Apple device does").
  This answers the open question below ("whether real iPhones do that").
- **Worked:** pair-setup-pin, pair-verify, FairPlay, SETUP, and 2,359 frames in
  47 seconds, none unreadable, none dropped.
- **Pacing** (`playout.rs`, new): frames carry the sender's timestamp to the
  sink, and `ReleaseClock` gives each a time to be shown, holding back only by
  a percentile of the recent lateness, up to a limit. The method is the Android
  AirPlay receiver by jqssun (`android-airplay-server`, GPL-3.0). In the first
  run the limit (40 ms) was too low: 16% of frames were late. Now 150 ms and
  the 97th percentile; not measured yet.
- **Not reviewed yet:** the gate change has had no consent review
  (`/op-review`); it must have one before it is merged.

### Trying it with an iPhone

On the Linux laptop, on the same Wi-Fi as the iPhone, with port 7000 and
mDNS (5353/udp) open:

    cargo run -p openplay-airplay-rx --example airplay_rx -- "OpenPlay Rust" out.h264

On the iPhone: Control Centre, Screen Mirroring, "OpenPlay Rust". Type `y`
and Enter in the terminal to Allow, then type the 4-digit code the terminal
shows into the phone. Stop with Ctrl-C and play the file:
`ffplay -f h264 out.h264`. The terminal prints frames per second every five
seconds. Note what fails and where: no "wants to cast" line means discovery
or `/pair-pin-start`; a code that is refused means pairing; a cast that starts
but gives no frames means FairPlay, the stream key or the mirror port.
