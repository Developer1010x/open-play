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
8. Wiring into `openplay-receiver` beside the UxPlay process (which stays the
   default until an iPhone has been tried), behind Allow.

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

### Slice 7: playback (23 Dec 2026)

`openplay-pipeline`'s `AirPlayReceiverPipeline`
(`src/airplay_receiver_pipeline.rs`): appsrc (H.264 byte-stream, one access
unit per buffer, at most `MAX_QUEUED_FRAMES` (6) queued, then the oldest is
dropped) →
`h264parse` → the decoder `build_decoder_element` picks (the same choice as
the OpenPlay receiver; nothing hardcoded) → `videoconvert` → RGBA appsink,
`sync=false`, no clock. `tests/airplay_receive.rs` pushes 30 access units
from x264 and gets 320x240 RGBA frames: macOS arm64 (`vtdec_hw`) and the
Ubuntu laptop (GStreamer 1.28.2, `vah264dec`). The first Linux run failed:
left to choose, x264 there encoded High 4:4:4 10-bit, and `vah264dec`
refused it (not-negotiated, no frame). The tests now ask for 8-bit 4:2:0,
which is what iPhones are expected to send (not checked with one).

After review (same day):

- **A refused stream.** A bus handler logs every error and warning (element
  name and GStreamer's text, never content). On an error the chain is built
  again once with `avdec_h264`, the last keyframe is replayed and units are
  discarded until the next one. If that fails too, `undecodable()` is true and
  the window says "This device's picture can't be decoded here." instead of
  waiting for ever. `with_decoders` (hidden) lets a test pass a decoder that
  refuses for certain.
- **Drops.** The crate's `keyframe` is true only on the first frame after a
  codec packet, so the pipeline reads NAL types itself (5 IDR, 7 SPS, 8 PPS).
  After any drop (the appsrc's `dropped` count), units are discarded until the
  next IDR; the last SPS/PPS are kept and put in front of an IDR that lacks
  them. A keyframe is queued even when the queue is full.
- **Lag.** At most 6 access units queued (with a byte cap as a backstop),
  not 8 MiB. Buffers carry a rising time (VideoToolbox holds frames that have
  none); the appsink does not sync. A `warn!` if the appsrc lacks
  `leaky-type` (GStreamer before 1.20).
- **Threads.** The receiver builds, rebuilds and drops the pipeline through
  `block_in_place` on its multi-thread runtime, and the frame callback checks
  the receiver's epoch.

Tests (`tests/airplay_receive.rs`, 7): frames out, a full queue drops until
the next keyframe and the picture comes back, a keyframe always queues, a
size change, teardown with frames queued does not hang, a refusing decoder
(caps for 7-pixel-wide H.264, so not-negotiated for certain) is replaced by
the software one, and with both refusing it says undecodable.

### Slice 8: wiring into openplay-receiver (23 Dec 2026)

`crates/apps/openplay-receiver/src/airplay_rx.rs` and
`src/window/apple_rx.rs`. A second switch under "More" on the waiting page, "Receive from
iPhone, iPad or Mac with OpenPlay's own receiver (beta)", off at every start,
on every platform. The UxPlay switch (Linux) stays the default; only one of
the two can be on. On: the control port is 7000, or any free port if 7000 is
taken (macOS's own AirPlay Receiver holds it), advertised over mDNS under the
receiver's display name.

- **`Admission`** is the window's prompt: Allow and Deny (buttons armed after
  the same 800 ms as every question), then the 4-digit code in the middle of
  the screen. Every call only changes a shared `AppleScreen`; `clear` is
  called with the crate's gate locked and touches nothing else. A prompt or
  code is named by an id that is never reused, also across a restart of the
  receiver (the crate's tickets start again at 1), so a tap cannot reach a
  later prompt.
- **One device on screen.** A second Apple device gets 409 from the crate's
  gate. An Apple device is refused (its reply dropped, which is Deny) while
  an OpenPlay sender has a prompt, a code or a tile up, or is in the session
  loop's `pending` at all: a remembered sender after Allow shows nothing
  while it proves its secret (`OpenPlaySide::pending`, set by
  `sync_pending` before the status goes back to Waiting and after every
  message). An OpenPlay sender gets `Busy` while an Apple device has a
  prompt, a code or a cast up, or holds the crate's gate at all (between
  Allow or the code and SETUP: `Gate::held`). Both sides check and raise
  under the OpenPlay status lock, taken first (`net/gate.rs`,
  `AppleAdmission::ask`).
- **Per ticket.** `cast_started` and `cast_ended` name the crate's ticket; a
  cast ends only for the ticket that started it, and a casting device cannot
  raise a prompt. `clear` and `remember` from a stopped receiver do nothing
  (the epoch). After the 200 of a `ReplyThenAsk`, the server asks only if
  the connection still holds the gate. **Deny for a connection that has
  paired or is casting closes it** (`server.rs`), which ends its cast: its
  attempt released the gate, so it must not cast on without it.
- **Remembered devices**: `paired-apple-devices.json` in the data directory
  (0600, through `PairedStore`): the device's Ed25519 key and the name it
  gave at SETUP. "Forget remembered Apple devices (N)" under the switch. The
  receiver's own key is kept in `airplay-receiver-key.json` (0600), so a
  remembered iPhone still knows it after a restart; forgetting devices keeps
  it.
- **Video**: the crate's `VideoSink` builds an `AirPlayReceiverPipeline` on
  the first codec packet or frame and writes decoded frames to the frame slot
  the window paints, full window, letterboxed, with the device's name and
  Stop. Stop (and Cancel on the code page) starts the receiver again, which
  closes the device's connections: the crate has no call to end one attempt.
- **Turning it off** drops the server, every cast and the advertisement, and
  takes down its prompt, code and picture; calls from its tasks still running
  are ignored (an epoch).

Tests (`cargo test -p openplay-receiver --lib airplay_rx`, plus
`an_apple_device_on_screen_makes_a_sender_busy` and
`an_apple_prompt_is_drawn_asks_for_attention_and_esc_is_deny`): the whole
receiver over loopback with the crate's test device (feature `test-client`,
`src/test_client.rs`): unknown device, pin-start, the prompt in
`AppleScreen`, a second device 409, Allow, the code, pairing, pair-verify,
FairPlay, SETUP, an x264 stream as `avcC` plus length-prefixed frames,
encrypted; 320x240 RGBA frames reach the window's frame slot (macOS and the
Ubuntu laptop). Then the same
device again: remembered, Allow asked, Deny refuses, no code. Unit tests for
the cross-protocol refusals, clear by ticket, the epoch, the ids and the 0600
files. Mutation check (`~/scripts/airplay-wire-mutate.sh`, not committed):
14 mutants, all killed: the OpenPlay side ignoring the Apple screen, the
Apple side ignoring OpenPlay or a pending sender, no sync before Waiting,
`busy` ignoring the held gate, a casting device asking, `cast_ended`
ignoring the ticket, `clear` and `remember` without the epoch, `clear`
ignoring the ticket (prompt, code), `decide` ignoring the id, a stopped
receiver still asking, a second prompt replacing the first. Plus
`deny_for_a_casting_connection_ends_its_cast` in the crate, which fails
when the close is taken out.
Each made a test fail.

The consent re-review's low follow-up is fixed in the crate: `Gate::transfer`
clears what the old connection showed (`clear(from)`, under the lock), with
`moving_the_gate_takes_down_what_the_old_connection_showed`, which failed
before the change.

### Where this stops (23 Dec 2026)

Done and tested without an Apple device: slices 1 to 8, and the mirror half of
5. Not done:

- **No Apple device has connected to any of this**, so whether an iPhone
  pairs, verifies, and plays, and how long it waits on Allow, is unknown.
- **NTP client** (UxPlay's `raop_ntp.c`): not needed for showing frames as
  they arrive; needed if audio is ever played in sync.
- **Audio** (type 96 streams): ports are opened and packets dropped.
- **HEVC**, and Bluetooth LE discovery `/info`.
- **The pause** a device signals is not shown (the last picture stays).
- **mDNS interfaces are not filtered** (Docker bridges are advertised too).
- **An Apple prompt hidden behind OpenPlay video**: not drawn over a cast, and
  refused before it is raised in every order found; if one were ever up
  behind a cast it would be inert (no timeout accepts) and keep other
  senders `Busy` until the device gives up.
- The consent re-review's open question stays open: an iPhone that closes the
  pairing connection before it pair-verifies on a new one is asked for the
  code again; whether real iPhones do that is unknown.
- The `consent-reviewer` agent was not run on the wiring (the agent that built
  it had no Agent tool); a self-review against its invariants was done.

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

**In the receiver (slice 8).** On the Linux laptop or the Mac, on the same
Wi-Fi as the iPhone, with TCP 7000 (or the port the switch shows) and mDNS
(5353/udp) open:

1. `cargo run -p openplay-receiver` (or the PC app's Receive page). On Linux,
   leave the UxPlay switch off.
2. Open **More** and tick "Receive from iPhone, iPad or Mac with OpenPlay's own receiver
   (beta)". The text under it names the port.
3. On the iPhone: Control Centre, Screen Mirroring, the receiver's name.
4. Press Allow on the receiver, then type the 4-digit code it shows into the
   iPhone. The picture should fill the window; Stop ends it.
5. Stop on the iPhone, mirror again: Allow is asked, no code. Then "Forget
   remembered Apple devices", mirror again: the code is asked.

Note where it fails: no prompt means discovery or `/pair-pin-start`; a
refused code means pairing; "Waiting for the picture" with no picture means
FairPlay, the stream key or the decoder (run with `RUST_LOG=debug`). On a
Mac, if the name does not appear on the iPhone, turn off System Settings,
General, AirDrop & Handoff, AirPlay Receiver and switch the receiver off and
on.

**Without the window.** The example writes the stream to a file:

    cargo run -p openplay-airplay-rx --example airplay_rx -- "OpenPlay Rust" out.h264

On the iPhone: Control Centre, Screen Mirroring, "OpenPlay Rust". Type `y`
and Enter in the terminal to Allow, then type the 4-digit code the terminal
shows into the phone. Stop with Ctrl-C and play the file:
`ffplay -f h264 out.h264`. The terminal prints frames per second every five
seconds.
