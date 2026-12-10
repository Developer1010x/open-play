# Cryptography status

This document exists because two of the crypto modules in this repository once
looked complete, were well commented, and could never have worked. Anyone
debugging an AirPlay receiver that "just rejects the connection" should read
this before reaching for tcpdump.

Original report: issue #8 (closed). Hardware confirmation is tracked in issue #27.

## Summary

| Component | Where | Status |
|---|---|---|
| HAP pair-setup (SRP-6a) | `airplay/srp.rs`, `hap_pairing.rs` | **Fixed**; the cast still cannot send video afterwards (see below) |
| HAP pair-verify | `airplay/hap_pairing.rs` | Implemented, **no callers** |
| Encrypted control channel | `airplay/control_channel.rs` | Used for `POST /stream` after transient pairing; video over it is **not implemented** |
| FairPlay | `airplay/fairplay.rs` | **Will not be implemented** (decision below), and not wired in — `fp_setup` has no callers |
| TLS certificates | `openplay-crypto/certs.rs` | In use — the receiver generates one on first launch |
| Signalling TLS config | `openplay-crypto/tls.rs` | In use at both ends — fingerprint pinning, which is **not** peer authentication |
| OpenPlay pairing / auth | `openplay-protocol/message.rs` | **Not implemented.** Messages defined, nothing sends or handles them |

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

### Caveat: still unconfirmed against hardware

**This has not been confirmed against physical Apple hardware.** The known
blocker is removed; that is not the same as proven working. No test in this
repository can substitute for a real receiver.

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

That attempt left the SRP question open. A later comment in `hap_pairing.rs` records that a Mac running AirTunes/950.7.1 returned a valid M2 once the `X-Apple-HKP` header was sent, and the error text in `session.rs` says transient pairing succeeds; neither has been re-checked here. The first attempt was not wasted: a 403 was
being reported as `Missing state TLV`, because `recv_response` never looked at
the HTTP status line and an empty body failed TLV8 decoding. That is precisely
the misleading-diagnostic problem this issue was filed about, one layer up. It
now reports the status and names the setting to change (`check_http_status` in
`hap_pairing.rs`, with four tests).

If you get further against real hardware, please add the result to issue #27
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

Anyone who disagrees is free to fork — that is what the GPL is for. It will not
land in this repository.

### Do not "fix" this by guessing

The original bug was invented constants that looked plausible and passed their
own tests. Replacing them with different invented constants would reproduce the
defect exactly. If you cannot verify the values against a working
implementation, leave them and leave the warning in place.

## TLS certificates and the signalling channel

`openplay-crypto` implements a full self-signed ECDSA P-256 certificate
lifecycle — `CertificateManager::load_or_generate`, `generate`, `cert_pem`,
`key_pem`, `cert_der`, `fingerprint`, and path helpers — plus `tls.rs`, which
builds the rustls configs the signalling channel uses.

Both now have callers. `receiver/src/net.rs` calls `load_or_generate` against
the data directory before anything else, so a certificate **is** generated on the
receiver's first launch; it advertises the SHA-256 fingerprint in the mDNS `fp`
TXT key and serves `server_config()`. `sender/src/casting.rs` calls
`client_config_pinned(fingerprint)` with the value it read from that TXT record,
and the `Protocol::OpenPlay` arm in `sender/src/app.rs` refuses to connect at all
if the receiver advertised no fingerprint — there is no unpinned fall-back.

Ordering matters and is deliberate: the receiver registers the mDNS service
*before* binding the socket, because the fingerprint in the TXT record has to
describe the certificate the server is about to present.

### What pinning does and does not buy

This is the part to get right, because it is easy to describe as more than it is.

The receiver's certificate is self-signed and its address is a bare LAN IP, so
neither end can use webpki's usual path — there is no CA to chain to and no
hostname to match. The pin replaces both, which gives:

- **Confidentiality against a passive eavesdropper.** Yes.
- **Detection of a substituted certificate on a later connection.** **No.** The
  sender takes the fingerprint from the mDNS record each time and stores none.
- **Authentication of the receiver.** **No.** The TXT record is unauthenticated.
  An attacker on the same LAN can advertise a receiver carrying their own
  fingerprint, and the sender will pin the attacker's certificate without
  complaint.

Authentication needs the user to confirm a code shown on both screens, which is
what `PairingChallenge` / `PairingResponse` / `PairingConfirm` in
`openplay-protocol` are for. **They are not wired up.** Nothing sends them and
nothing handles them, and the session goes straight from negotiation to SDP.

In their absence the receiver's **consent prompt** is the entire access-control
story: no sender is accepted until a human presses Allow. That is a real gate —
it is not a substitute for pairing, and it should not be described as one. See
[architecture.md](architecture.md#consent-is-the-security-model).

### Tests

`crates/openplay-crypto/tests/tls_handshake_test.rs` runs a real handshake three
ways: it succeeds when the fingerprint matches; it fails when a different
certificate is presented, which is what proves the verifier is not simply
accepting everything; and a stock verifier with an empty trust store is shown to
reject the very certificate the pinning verifier accepts, which is what makes
pinning necessary here rather than merely convenient.

`crates/openplay-signaling/tests/loopback.rs` carries the same property up a
layer: a client pinning the wrong certificate is refused at the transport.
