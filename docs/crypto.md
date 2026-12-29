# Cryptography status

This document exists because two of the crypto modules in this repository once
looked complete, were well commented, and could never have worked. Anyone
debugging an AirPlay receiver that "just rejects the connection" should read
this before reaching for tcpdump.

Original report: issue #8 (closed). Transient pairing was reported working against hardware in issue #27 (closed; no log or capture is kept in the repo, not independently reproduced); video after pairing is tracked in issue #66.

## Summary

| Component | Where | Status |
|---|---|---|
| HAP pair-setup (SRP-6a) | `airplay/srp.rs`, `hap_pairing.rs` | **Fixed**; the cast still cannot send video afterwards (see below) |
| HAP pair-verify | `airplay/hap_pairing.rs` | Implemented, **no callers** |
| Encrypted control channel | `airplay/control_channel.rs` | Used for `POST /stream` after transient pairing. Video over it is **not implemented**: every receiver tested needs FairPlay for the mirror stream (see "Mirroring after pairing") |
| FairPlay | `airplay/fairplay.rs` | **Will not be implemented** (decision below), and not wired in — `fp_setup` has no callers |
| AirPlay audio key wrap (RAOP `et=1`) | `airplay/raop/crypto.rs` | Implemented with Apple's published **public** key only; not tested against hardware (see below) |
| TLS certificates | `openplay-crypto/certs.rs` | In use — the receiver generates one on first launch |
| Signalling TLS config | `openplay-crypto/tls.rs` | In use at both ends — pinned for discovered receivers, unpinned for IP-added ones |
| OpenPlay approval code and remembered devices | `openplay-crypto/pairing.rs` | In use. Tested in one process; not reviewed by an outside expert |

## HAP pair-setup — fixed

### What was wrong

`SRP_N_HEX` claimed in its doc comment to be "SRP-6a 3072-bit prime (RFC 5054
appendix A)". It began with the right digits and then diverged. Three
independently checkable facts:

- 772 hex digits — **3088 bits, not 3072**
- **not equal** to the RFC 5054 appendix A prime
- **composite** (Miller-Rabin, bases 2..37)

SRP requires both parties to agree on `N`, and requires `N` to be prime. Neither
held, so no `pair_setup` could ever agree on a session key with a real
accessory. The failure appears at the SRP proof exchange (M3/M4), which looks
like a rejection rather than a crypto fault — hence the wasted debugging time.

### What it is now

The modulus is the real RFC 3526 group 15, which RFC 5054 appendix A adopts for
SRP with `g = 5`. It is **generated, not copied**:

```
N = 2^3072 - 2^3008 - 1 + 2^64 * ( floor(2^2942 * pi) + 1690314 )
```

`srp::tests::srp_group_matches_rfc3526_formula` checks `N` against a rearrangement
of that formula rather than recomputing pi to 900 digits, bounding the pi term to
about 21 decimal digits. Be precise about what that does and does not pin: it
constrains roughly the top 130 bits and the low 64 bits of `N`. A corrupted digit
in the middle would pass *this* test — it is caught by the primality and
safe-primality tests instead, which is why all of them exist rather than any one
of them.

The other constant tests check the properties SRP actually depends on: 3072 bits,
prime, `(N-1)/2` prime, and `g = 5` a generator of the full group.

On that last point: RFC 3526 itself specifies `g = 2`, but SRP needs a generator
of the whole of `Z_N*`, and 2 is a quadratic residue mod this N while 5 is not.
The test asserts both — `5^q == N-1` and `2^q == 1`.

### Why the tests are shaped the way they are

`client_and_reference_server_agree` runs the client against an independently
written implementation of the SRP server side. That is the test that proves
interoperability of the *maths*.

**It is not sufficient on its own, and this matters.** If a wrong modulus were
restored, a round-trip test would still pass, because client and reference server
share the same `N` and will agree on a wrong group just as happily as a right
one. That is the same self-consistency trap the FairPlay tests fall into, which
pass by checking that the seed decodes to its own ASCII string and that the
cipher round-trips with the key it was handed.

So the constant's *properties* are pinned separately from the protocol
round-trip, and `matches_an_srptools_known_answer_vector` checks the client
against fixed values attributed to another implementation.

### Other changes made at the same time

The rest of the SRP-6a maths was audited against RFC 5054 and was already
correct: `u`, `x`, `k`, `S`, `K`, `M1` and `M2` all match, with SHA-512 as HAP
requires. Two aborts RFC 5054 §2.5.3 mandates were missing and have been added —
reject `B mod N == 0` and `u == 0`. Both indicate a broken or hostile server,
and continuing would derive a session key an attacker can predict.

The private exponent was reduced from 2048 bits to 256. The old code called
`random_bigint(256)` against a parameter named `bytes`.

### Reported against hardware: pairing only

**Transient pairing was reported working against a real receiver.** A run
reported in issue #27 (2026-08-26, wire-tested; no log or capture is kept here,
not independently reproduced) reached `SRP-6a verification successful` against a Mac running
AirTunes/950.7.1 (AirPlay Receiver set to *Everyone*); its 384-byte public key
confirms the 3072-bit group from the far side, and an encrypted `GET /info`
returned `200 OK`. Getting there took #41 (`X-Apple-HKP`), #42/#43 (`g` hashed in
its minimal encoding; transient pairing ends at M4) and #44. **Mirroring after
pairing is not built.** The receivers tested need FairPlay for it; see
"Mirroring after pairing" below (issue #66).

There are two probes for this:

```console
cargo run -p openplay-airplay --example pair_probe -- <ip>:7000        # transient
cargo run -p openplay-airplay --example pair_probe -- <ip>:7000 1234   # with PIN
cargo run -p openplay-airplay --example control_probe -- <ip>:7000     # pairing + encrypted channel
```

Note that success here does not mean a cast will work: after transient pairing
the sender sends `POST /stream` over the encrypted channel and then stops with an
error, because the mirror stream cannot yet send video over that channel
(`negotiate_with_auth` in `session.rs`).

### Mirroring after pairing: what receivers require (issue #66)

Issue #66 asked for the mirror stream to be sent after transient pairing, and
proven on a receiver that does not need FairPlay. **It was not built**, because no
receiver tested gets that far without FairPlay. This is what was found.

**UxPlay 1.73.7** (the GPL receiver, run on a Mac on loopback, 12 Dec 2026) does
not support OpenPlay's AirPlay path at any step. It also needs FairPlay for the
mirror stream key:

1. **No HTTP `POST /stream`.** UxPlay handles a request with no `CSeq` header
   only as HLS video. It drops OpenPlay's `GET /info`, which is HTTP and has no
   `CSeq`, without a response: `ignoring AirPlay video streaming request (use
   option -hls to activate HLS support)` (`lib/raop.c`). With `-hls`, its HTTP
   routes are `/reverse`, `/play`, `/stop`, `/action`, `/fp-setup2`,
   `/server-info`, `/playback-info` and `PUT`; there is no `/stream` route.
2. **No HAP transient pairing.** UxPlay clears feature bit 48 (`uxplay.cpp`,
   `dnssd_set_airplay_features(dnssd, 48, 0)`; advertised `Features` =
   `0x527FFEE6`, high word 0). Its `/pair-setup` takes only a 32-byte Ed25519
   key. A HAP TLV8 M1 sent over RTSP gets `*** ERROR: Invalid pair-setup data`.
   OpenPlay's bit-48 check would refuse UxPlay before it tried to pair.
3. **The mirror stream key comes from FairPlay.** UxPlay mirrors through RTSP
   `SETUP`, not `/stream`. The first `SETUP` must carry `ekey` (72 bytes) and
   `eiv`. UxPlay decrypts `ekey` with `fairplay_decrypt` (`lib/raop_handlers.h`),
   which needs the 164-byte key message from the sender's `/fp-setup`
   (`lib/fairplay_playfair.c`). The video AES-CTR key and IV are SHA-512 of
   `"AirPlayStreamKey<streamConnectionID>"` (and `"AirPlayStreamIV…"`) with that
   decrypted key (`lib/mirror_buffer.c`). The UxPlay wiki page
   [AirPlay2](https://github.com/FDH2/UxPlay/wiki/AirPlay2) describes the same
   chain. A `SETUP` without `ekey` gets `200 OK` and a `dataPort`, but UxPlay
   logs `*** ERROR: Mirroring not initialized at SETUP, playing will fail!` and
   drops the connection.

Source lines for the three points above, read from the vendored tree
(`third_party/uxplay/`, as upstream wrote it) on 15 Dec 2026. Reading only: nothing was
run, and no receiver was re-tested for this note.

- `ekey` and `eiv` are read from the `SETUP` plist at `lib/raop_handlers.h:624-630`
  and copied at `:792-795`; `fairplay_decrypt` is called at `:804`.
- The video AES key and IV are SHA-512 of the `AirPlayStreamKey…` / `AirPlayStreamIV…`
  strings plus that decrypted key (`lib/mirror_buffer.c:52-62`). The ECDH secret
  from pairing is only hashed on top of it (`lib/raop_handlers.h:822-826` onward).
- There is no unencrypted mirror path: every payload goes through
  `mirror_buffer_decrypt` (`lib/raop_rtp_mirror.c:455`). Without `ekey`, `SETUP`
  logs "Mirroring not initialized" and disconnects (`lib/raop_handlers.h:967`).
- Feature bit 48 is cleared at `uxplay.cpp:2056`.

UxPlay is therefore not a receiver to test issue #66 against.

The mirror stream sent after UxPlay's own pairing would not use the HAP control
channel either. It goes on a separate TCP connection to the `dataPort`, with each
payload under AES-CTR. So "encrypt `MirrorStream` with the control-channel keys"
is not what UxPlay expects.

Reaching the mirror stream therefore depends on FairPlay in every receiver
examined. OpenPlay does not implement FairPlay and will not work around it (see
the decision below), so this path is closed for these receivers regardless of
implementation details on either side.

**Mac (AirTunes/950.7.1)**, from issue #66: after transient pairing, `/fp-setup`
answers 400, RTSP `SETUP` 455 and `/stream` 404. That is the same wall.

**What would work without FairPlay.** The mirror-packet format says only that
"the payload can be optionally AES encrypted"
([airplay-spec, stream packets](https://openairplay.github.io/airplay-spec/screen_mirroring/stream_packets.html)).
A receiver that accepts `POST /stream` with no authentication and no key already
gets video from the existing unauthenticated path. That path is unchanged and,
like everything else here, not confirmed on hardware. No receiver found so far
both pairs transiently and then mirrors without FairPlay. If you have one, report
it on issue #66 with `RUST_LOG=openplay_airplay=debug` logs from both ends.

### What a real attempt actually produced

Run against a MacBook Air (`Mac16,12`, AirTunes/950.7.1), `GET /info` succeeded —
1157-byte plist, features `0x38174FDE4A7FCFD5`, mirroring, video and audio all
advertised, HK pairing required, transient pairing supported.

**Every other endpoint answered `403 Forbidden`** with an empty body:
`/pair-setup`, `/pair-pin-start`, `/fp-setup`, `/server-info`, `/auth-setup`.
Adding `User-Agent` and `X-Apple-*` headers changed nothing.

That is macOS's AirPlay Receiver *access policy*, not a pairing failure. Its
default setting is "Current User", which refuses any device not signed into the
same Apple ID, and it is enforced before any crypto runs. To test the SRP path
the receiver must be set to "Anyone on the same network" in
**System Settings → General → AirDrop & Handoff → AirPlay Receiver**.

That attempt left the SRP question open; issue #27 later answered it (see above). The first attempt was not wasted: a 403 was
being reported as `Missing state TLV`, because `recv_response` never looked at
the HTTP status line and an empty body failed TLV8 decoding. That is precisely
the misleading-diagnostic problem this issue was filed about, one layer up. It
now reports the status and names the setting to change (`check_http_status` in
`hap_pairing.rs`, with four tests).

If you get further against real hardware, please add the result to issue #66
either way.

## FairPlay — not fixed

Apple TV 3rd gen and some other receivers require FairPlay authentication before
accepting a mirror stream. `fairplay.rs` implements the three-round
`POST /fp-setup` framing correctly, and then derives the AES-128 key as:

```
key = SHA-512(server_data || FAIRPLAY_SEED)
```

where `FAIRPLAY_SEED` is the ASCII string `AirPlay-FairPlay-Setup-Key-Seed1`.
Real FairPlay uses Apple's fixed key tables and a specific challenge-response
transform. Neither is present, so every key derived here would be wrong.

**The module is not wired in.** `fp_setup` has no callers: `session.rs` never
references `fairplay.rs`. That, and only that, is what keeps the placeholder keys
off the wire — the model-string check described below never had anything to do
with it.

`negotiate_with_auth` used to *refuse* `AppleTV2,*` / `AppleTV3,*` outright on
the model string read from `/info`. It no longer does, because the string is
self-reported and third-party receivers borrow it for client compatibility (the
comment in `session.rs` records one such receiver).

What replaced the refusal is a check on feature bit 48, the receiver's own
statement about whether it supports transient pairing. A receiver without it is
turned away with a reason, which mentions FairPlay when the model string is an
Apple TV 2 or 3. The model string alone produces a warning only.

`fp_setup` does log a warning on entry (`fairplay.rs:94`) saying it cannot
interoperate — but since nothing calls it, that warning never fires. Treat the
module as documented dead code; the decision below is why it stays that way.

### Decision: FairPlay will not be implemented here

**This is settled, not pending.** Issue #8 raised porting the real key material
as future work; the answer is no, and this section is the record of that so the
question does not get reopened as an oversight.

What a port would require is two separate things, which is why it was never
comparable to the SRP fix:

1. The key tables
2. The challenge-response transform

RPiPlay and UxPlay both implement this and are GPL, so their *code* is
licence-compatible with this project. But the thing that would actually have to
be copied is not really code — it is Apple's fixed key tables, and the transform
exists to enforce FairPlay DRM. Vendoring it here is DRM circumvention
regardless of which repository it is copied from, and GPL compatibility does not
change that.

Note the asymmetry with SRP, which is why one was fixed and the other will not
be. SRP was a single published IETF constant: derivable from a formula, and
verifiable from first principles by anyone, which is exactly what
`srp.rs`'s property tests now do. FairPlay is proprietary key material that
cannot be derived, only copied, and cannot be verified without hardware. A fix
we could not verify would be indistinguishable from the bug we just removed.

**Consequences, stated plainly:**

- Apple TV 2nd and 3rd generation will not be supported. They are turned away
  by the transient-pairing feature check, not by model string.
- Receivers that do not demand FairPlay are not blocked by this decision. That does not mean they work today: see the encrypted-channel limitation above.
- `fairplay.rs` stays in the tree as documented dead code rather than being
  deleted, because the `POST /fp-setup` framing is correct and useful as
  protocol documentation. It has no callers and must not acquire any.

Anyone who disagrees is free to fork — that is what the GPL is for.

### Revised 13 December 2026: receiving from Apple devices via UxPlay

The maintainer decided to **vendor UxPlay** (`third_party/uxplay/`, v1.73.7,
kept as upstream wrote it, with credit in `third_party/README.md`; the binary
is built with the patches in `patches/uxplay/`, none of which touch
`lib/playfair`) so that iPhones, iPads and
Macs can mirror to an OpenPlay machine. UxPlay includes `lib/playfair`, an
implementation of the FairPlay handshake those devices require. This was chosen
over the alternatives that were put to him first: running a UxPlay the user
installs from their distribution (no FairPlay code in this repository), or
bundling only a UxPlay binary. The circumvention concern in the decision above
was raised before he decided, and it applies to the vendored copy.

What changes and what does not:

- **Receiving** (Apple device → OpenPlay machine): through UxPlay, a separate
  GPL-3.0 program built by `scripts/build-uxplay`. Its FairPlay code is
  UxPlay's, kept unmodified and attributed, not rewritten here.
- **Sending** (OpenPlay → Apple TV or Mac): **unchanged.** `fairplay.rs` keeps
  its placeholder keys and has no callers. Do not wire it up, and do not copy
  key material from `third_party/` into `crates/`.
- The rule below still holds: nothing here is guessed. The vendored code is
  used as its authors ship it.

### Revised 22 December 2026: OpenPlay's own AirPlay receiver, in Rust

The maintainer decided to **replace UxPlay with OpenPlay's own receiver, written
in Rust**, including the FairPlay handshake iPhones, iPads and Macs require for
mirroring. UxPlay works, but it is a separate program with its own window and
its own PIN, so iPhone casts never pass OpenPlay's Allow screen and code
(`docs/uxplay-wiring.md`). This reverses, for receiving only, "FairPlay will not
be implemented here" and the 13 December rule that UxPlay's FairPlay code is not
rewritten. The circumvention concern above was put to the maintainer again
before this decision.

- **Receiving:** the Rust receiver is a port of UxPlay (GPL-3.0, credited in
  `third_party/README.md` and the new crate's README). Its FairPlay code lives
  in that crate, ported from `third_party/uxplay/lib/playfair`.
- **Verification, not guessing:** every FairPlay function must give the same
  bytes as UxPlay's C for the same input, checked by tests that run both. No
  value is typed in from memory or derived by hand.
- **Sending: unchanged.** `fairplay.rs` in `openplay-airplay` keeps its
  placeholder keys and has no callers.
- UxPlay stays in `third_party/` until the Rust receiver replaces it on a real
  iPhone.

### Do not "fix" this by guessing

The original bug was invented constants that looked plausible and passed their
own tests. Replacing them with different invented constants would reproduce the
defect exactly. If you cannot verify the values against a working
implementation, leave them and leave the warning in place.

## AirPlay audio (RAOP) — public key only

Classic AirPlay audio can be sent unencrypted (`et=0`), which OpenPlay prefers,
or with the AirPort Express "RSA" scheme (`et=1`): a random AES-128 key and IV,
the key wrapped with RSAES-OAEP (SHA-1, MGF1-SHA-1, empty label) under Apple's
RSA public key, each audio payload AES-128-CBC encrypted from the same IV over
its whole 16-byte blocks. FairPlay (`et=3`, `et=5`) and MFi-SAP (`et=4`) are
refused; `fairplay.rs` stays uncalled.

**The key.** Only the public half is in the repository, and only the public half
is needed: a sender wraps, it never unwraps. No private key is included or
derived. The 2048-bit modulus (exponent 65537) is in
`APPLE_RAOP_RSA_MODULUS`. It was taken from OwnTone `src/outputs/raop.c`
(`raop_rsa_pubkey`, raw bytes) and checked against a second, independent copy
in libraop `src/raop_client.c` (`rsa_encrypt`, base64 `59dE8qLieItsH1Wg…hEew==`):
both decode to the same 256 bytes, whose SHA-256 is

```
bcab8f192eb454017f0cad661cb3da4b58ead76d09737eb8ad9dcd9a565791d0
```

`apple_modulus_fingerprint_is_pinned` fails if a single byte changes.

**Why the tests are shaped this way.** As with SRP, a round trip alone would
pass with a padding mistake made the same way on both sides. So OAEP is pinned
to an outside known answer: RFC 8017 / RSA Labs `oaep-vect.txt` Example 1.1
(fixed seed in, exact ciphertext out), copied from the Go standard library's
`crypto/rsa/rsa_test.go`. The CBC step is pinned to NIST SP 800-38A F.2.1, and
the same bytes were reproduced with `openssl enc -aes-128-cbc -nopad`. The
fake-receiver test unwraps the key with that RFC *test* key pair, never Apple's.

**Caveats.** Not tested against real AirPlay hardware. The modular
exponentiation is `num-bigint`'s, which is not constant time; for a public-key
operation on a fresh random session key this is the same exposure OwnTone has
with libgcrypt's public-key path, but it has not been reviewed by an outside
expert. The `Apple-Response` to our `Apple-Challenge` is not verified, so the
receiver is not authenticated: this scheme only keeps the sound from passive
listeners on the LAN.

## TLS certificates and the signalling channel

`openplay-crypto` implements a full self-signed ECDSA P-256 certificate
lifecycle — `CertificateManager::load_or_generate`, `generate`, `cert_pem`,
`key_pem`, `cert_der`, `fingerprint`, and path helpers — plus `tls.rs`, which
builds the rustls configs the signalling channel uses.

Both now have callers. `receiver/src/net/` calls `load_or_generate` against
the data directory before anything else, so a certificate **is** generated on the
receiver's first launch; it advertises the SHA-256 fingerprint in the mDNS `fp`
TXT key and serves `server_config()`. `sender/src/casting/openplay/connect.rs` calls
`client_config_pinned(fingerprint)` with the value it read from that TXT record,
and the `Protocol::OpenPlay` arm in `sender/src/app/casts.rs` refuses to connect if a
discovered receiver advertised no fingerprint. There is no fallback. Only a
receiver which the user added by IP uses `client_config_unpinned`, which records
the fingerprint for the approval code to check.

Ordering matters and is deliberate: the receiver registers the mDNS service
*before* binding the socket, because the fingerprint in the TXT record has to
describe the certificate the server is about to present.

### What pinning does and does not buy

This is the part to get right, because it is easy to describe as more than it is.

The receiver's certificate is self-signed and its address is a bare LAN IP, so
there is no CA to chain to and no host name to match. The pin gives:

- **Confidentiality against a passive eavesdropper.** Yes.
- **Authentication of the receiver.** **No**, not by itself. The mDNS TXT record
  is unauthenticated, and anyone on the LAN can advertise their own fingerprint.
- **Noticing a changed certificate later.** The sender takes the pin from mDNS
  each time. But a remembered secret is stored against the fingerprint, so a new
  certificate means a code is asked again.

Authentication comes from the approval code below.

## The approval code

`openplay-crypto/src/pairing.rs`.

1. The user presses **Allow** on the receiver.
2. The receiver shows a random 6-digit code.
3. The user types it on the sender.
4. Both ends run SPAKE2 with the code as the password. The code is never sent.
5. Each end proves the resulting key with an HMAC which includes its side
   (sender or receiver) and the receiver's certificate fingerprint.

What this gives:

- One guess per exchange, and so one guess per Allow. A wrong code ends the
  request.
- A recording cannot be searched offline for the code.
- A relay with its own certificate gets a different fingerprint and fails.
- One end's proof cannot be sent back as the other's.
- The sender does not accept `SessionAccept` without the receiver's proof.

**Remembered devices.** After a good code, both ends derive a long-term secret.
The receiver stores it under the sender's ID (only if "Remember this device" is
ticked) in `paired-senders.json`. The sender stores it under the receiver's
fingerprint in `paired-receivers.json`. Both are in the data directory, mode
`0600` on Unix (for Windows see below). Later, each end proves the secret with
fresh nonces from both sides. The Allow button is still needed. **Forget
remembered devices** on the receiver deletes its file.

The secrets are stored as plain text, protected only by file permissions. Anyone
who can read them can skip the code, but not the Allow button.

**On Windows there is no owner-only rule.** The receiver's private key
(`openplay.key.pem`) and the two files above get no access list of their own and
none is checked: they take the one of the data directory,
`%APPDATA%\openplay\OpenPlay\data`, which is inside the user's profile. A
profile as Windows creates it gives access to that user, SYSTEM and
Administrators. So another ordinary user of the PC cannot read the files, but an
administrator can, a domain that roams or redirects `%APPDATA%` copies them to
its server, and a file moved in from another folder keeps the access list it had
there. On Unix a key found readable by others is tightened with a warning
(`enforce_key_permissions` in `openplay-crypto/src/certs.rs`); on Windows that
check does nothing. Not tried on a Windows PC with two user accounts.

This is not a replacement for the Allow button, and it has not been reviewed by
an outside security expert or tried between two machines.

### Tests

`crates/core/openplay-crypto/tests/tls_handshake_test.rs` runs a real handshake three
ways: it succeeds when the fingerprint matches; it fails when a different
certificate is presented, which is what proves the verifier is not simply
accepting everything; and a stock verifier with an empty trust store is shown to
reject the very certificate the pinning verifier accepts, which is what makes
pinning necessary here rather than merely convenient.

`crates/net/openplay-signaling/tests/loopback.rs` carries the same property up a
layer: a client pinning the wrong certificate is refused at the transport.

The approval code is tested in `pairing.rs` (wrong code, wrong certificate,
reflected proof, replayed nonce) and through the session loops in
`receiver/src/net/` and `sender/src/casting/openplay/`.
