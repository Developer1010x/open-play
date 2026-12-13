# Present from a browser: design and spike results

Status: **design only. Nothing here is built.** A spike was run on
13 December 2026 to answer the feasibility questions; its commands and output
are at the end, verbatim.

The feature: a guest opens the receiver's address in Chrome, Edge or Firefox,
picks a screen, window or tab with `getDisplayMedia`, and casts to the OpenPlay
receiver over WebRTC with nothing installed. The receiver serves the page.

## Recommendation: build, with conditions

The plumbing works with what exists: the browser can speak the signaling as it
is, run the **same** code exchange (the Rust `pairing.rs` compiled to
WebAssembly, unchanged), and the receiver's `webrtcbin` answers a browser
offer. One receiver fix is needed for codecs (below).

The condition is about security. With the receiver's self-signed certificate,
**a browser sender has no protection against an attacker who sits on the
network path** (ARP spoofing, a fake Wi-Fi access point). The Rust sender has
that protection; the browser cannot, because page JavaScript cannot see the
TLS certificate. Allow and the code still stop everyone else. So:

1. Browser casting is **off by default** on the receiver, turned on by a
   setting.
2. The consent prompt says the request comes **from a web browser** and that
   it is not verified as the Rust sender is.
3. Browser senders are **never remembered**. Every browser cast needs Allow and
   a code.
4. A **bring-your-own-certificate** setting (a certificate the guests'
   browsers already trust, for example from an organisation's own CA) is
   offered as the secure mode, and the docs say plainly that without it the
   path is not protected against an on-path attacker.

Do not build publicly-trusted per-device certificates (a project-run domain)
now. The cost and the privacy trade are covered below.

## How it would work

```
Guest browser                                Receiver
  GET https://<receiver-ip>:<port>/   ─────► same TLS port as signaling; serves
  (clicks through the certificate             index.html, app.js, pairing.wasm
   warning, unless option D or E below)       (embedded in the binary)
  wss://<receiver-ip>:<port>/          ─────► WebSocket upgrade; Origin must be
                                              this receiver's own origin
  session_request {display_name, h264}  ───► prompt: "<name> (web browser)"
                                              person presses Allow
                         pairing_challenge ◄─ code shown on screen
  guest types code; wasm runs SPAKE2
  pairing_response                      ───► check proof (one try)
                pairing_confirm, session_accept ◄─
  getDisplayMedia (on a click)
  RTCPeerConnection, H.264 preferred
  sdp_offer, ice_candidate…             ───► ReceiverPipeline answers,
                       sdp_answer, ice…    ◄─ only H.264 accepted
  media over DTLS-SRTP, LAN host candidates
  session_end                           ───►
```

The page uses the existing JSON messages unchanged (`type` tag, snake_case,
from `crates/core/openplay-protocol/src/message.rs`). The receiver's gate in
`crates/apps/openplay-receiver/src/net/gate.rs` is unchanged: Allow first, then
the code, no timeout that accepts, one prompt at a time. Because the receiver
serves the page, the page and receiver always agree on `PROTOCOL_VERSION`.

## 1. Crypto: the same code exchange in the browser

**Yes.** `crates/core/openplay-crypto/src/pairing.rs`, included unmodified with
`#[path]`, compiles for `wasm32-unknown-unknown` with the workspace's locked
versions (spake2 0.4.0, curve25519-dalek 4.1.3, rand 0.8.8, getrandom 0.2.17,
hmac 0.12.1, sha2 0.10.9). The one addition is `getrandom = { version = "0.2",
features = ["js"] }` for the wasm target, so the code comes from
`crypto.getRandomValues`. Without it the build fails (output below).

The wasm half was run in Node against the native receiver half: the right code
is accepted both ways; a wrong code, and the right code with a relay's
fingerprint, are rejected both ways. Size: 193,526 bytes after `wasm-bindgen`,
before `wasm-opt` or size settings.

Rewriting SPAKE2 in JavaScript is not an option worth considering: it would be
a second implementation that has to match the `spake2` crate's transcript
exactly, and nobody would review it.

`PairedStore` compiles too but has no file system in a browser. It is not used:
browser senders are not remembered.

## 2. The binding problem

### What the binding protects today

The Rust sender puts the fingerprint of **the certificate on the TLS connection
it actually made** into the SPAKE2 identities and the proofs. Suppose a relay M
sits in the middle, showing its own certificate to the sender and talking to
the real receiver R. The person presses Allow on R, R shows a code, the user
types it at the sender. M can pass the SPAKE2 messages through, but the sender
computes with M's fingerprint and R with its own, so the proofs fail
(`the_right_code_over_the_wrong_certificate_is_rejected`).

This matters for more than the code. Once the proofs match, the sender knows
the TLS channel ends at R, so the SDP that follows is R's, so the DTLS
fingerprint in it is R's, so the media is encrypted to R. Without the binding,
M passes the code exchange through untouched (it never learns the key, but it
does not need to), then rewrites the SDP and sees the screen.

### What a browser loses

Page JavaScript cannot read the certificate of its own connection. More
fundamentally: **anything the page checks is decided by whoever served the
page.** If M is in the middle, M serves the page, the guest types the code into
M's page, and M uses it to complete the real exchange with R using R's correct
fingerprint. R sees a correct code and lets M in. In the browser, only checks
done by the browser itself (certificate validation) or by the person in the
browser's own UI count.

### Options

| Option | What it takes | What remains |
|---|---|---|
| A. Accept the self-signed warning as the trust step. Page gets the fingerprint from the receiver and runs the same exchange | Nothing extra | **On-path attacker wins**: gets the code, sees the guest's screen, controls what the receiver shows. The guest is trained to click through the warning, and M's warning looks identical. Passive eavesdroppers, remote guessers and LAN devices not on the path are still stopped by TLS, Allow and the one-try code |
| B. The receiver's waiting page shows its certificate fingerprint; the guest compares it with the browser's certificate viewer before typing the code | A screen element; instructions | Works only if the guest really compares. A short form must be long: a 32-bit prefix (8 hex digits) can be matched by an attacker grinding certificates in minutes; use at least 64 bits, better the full value. The viewer is several clicks deep. Expect most guests to skip it. The receiver's fingerprint is SHA-256 of the DER certificate, the same value browsers show |
| C. Browser's own "remember this exception" (trust on first use) | Nothing | The first visit is unprotected, and guests are mostly first-time visitors. A changed certificate warns again, but guests click through |
| D. Bring your own certificate: the receiver loads a certificate and key the guests' browsers already trust (organisation CA on managed laptops, or the organisation's own public domain) | A config setting for cert and key paths; the organisation handles issue and renewal | The browser validates, so the page is R's page and the exchange is sound. Remaining: the guest must open the right name (show it as a QR code on the receiver). Renewal changes the fingerprint, so remembered Rust senders enter a code once more |
| E. Project-run domain with a publicly trusted certificate per device (`<device-id>.<project-domain>` resolving to the LAN address, issued with ACME DNS-01) | A domain, a DNS service, issuing infrastructure and CA rate limits; the receiver must reach the internet to renew (lifetimes are getting shorter) | Sound like D, but: every DNS lookup tells a third party a cast is happening (the project already refuses STUN for this reason); Certificate Transparency logs publish names unless a wildcard is used; routers with DNS rebinding protection refuse names that resolve to private addresses, which breaks it; an outage of the project's service breaks casting |
| F. Bind the code exchange to the WebRTC DTLS fingerprints instead of TLS (the page can read both from the local and remote SDP) | Protocol change on both sides | Only helps when the page code itself is trusted. With the page served by the receiver under option A, M serves the page and the binding is bypassed. It does help if the page comes from a trusted origin (option D or E, or a project-hosted page reaching the receiver through the planned Reach relay), and it would protect the media against a compromised signaling path |

**Recommendation:** A as the default when the setting is on, with the browser
label on the prompt and the limitation stated; B shown on the waiting page for
those who will check; D as the secure mode. Not E. F later, together with
Reach, if a hosted page is ever wanted.

What none of the options change: **Allow, then the code, every time.** A browser
request raises the same exclusive prompt; a second asker gets `Busy`; a wrong
code ends the request.

## 3. Certificates and secure context

`getDisplayMedia` needs a secure context. MDN: "This feature is available only
in secure contexts (HTTPS)", and it must be called from a user action
(transient activation). The spike confirms it in Chrome 158: over
`http://<LAN IP>`, `isSecureContext` is false and `getDisplayMedia` is
`undefined`. Over `https://<LAN IP>` with a self-signed certificate the page is
refused until the certificate is accepted; once accepted (in the spike, with
`--ignore-certificate-errors`), it is a secure context and `getDisplayMedia` is
a function. `http://localhost` would be secure but is useless for a guest.

Options for the certificate warning, and their cost:

| Option | Cost to the guest | Cost to the project / organisation |
|---|---|---|
| Click through the warning (A) | One "Advanced, proceed" page per browser profile; security as in option A | None |
| Local CA installed on guest machines | Installing a root certificate, which contradicts "nothing installed"; a root that can sign anything is a large thing to ask a guest to trust | A CA and a way to distribute it. Only realistic for managed fleets, where D is simpler |
| Organisation-trusted certificate (D) | None | Issue and renew; one config setting in OpenPlay |
| Public per-device certificate (E) | None | Domain, DNS service, issuing, privacy and rebind problems above |

Not verified: that a real interstitial click-through (rather than the command
line flag) gives the same secure context in Chrome, Edge and Firefox, and that
the click-through also lets the page's `wss://` connection to the same host and
port succeed. Firefox keeps exceptions per host and port, which is one reason to
serve the page on the signaling port (section 5). These are tier 3 checks.

## 4. Signaling and media

**Signaling: yes, as it is.** Messages written the way a page would write them
with `JSON.stringify` parse and pass `validate()` (spike output below). The
server pings with WebSocket ping frames, which browsers answer on their own.
The page maps `RTCIceCandidate.sdpMid` and `sdpMLineIndex` to `sdp_mid` and
`sdp_mline_index`, and the end-of-candidates `null` to `ice_complete`.

**Media: needs one receiver fix.** `ReceiverPipeline`
(`crates/media/openplay-pipeline/src/receiver_pipeline.rs`) links every video
pad to `rtph264depay ! h264parse ! decoder`. The receiver's `webrtcbin` has no
transceivers and no codec preferences. Fed a Chrome-shaped offer (VP8, VP9,
H.264 in that order), it answers with **all three, VP8 first**, so the browser
would send VP8 and the H.264 chain would get nothing: a black screen. Two fixes,
both shown working in the spike:

- **Receiver (required):** before applying the offer, add a `recvonly` video
  transceiver whose `codec-preferences` allow only H.264. The answer then holds
  only H.264. This is the authoritative fix, since the receiver should not
  trust any offerer's ordering.
- **Page (also):** call `setCodecPreferences` with H.264 first.

Chrome 158 lists H.264 in `RTCRtpSender.getCapabilities('video')` and has
`setCodecPreferences`. Firefox's H.264 comes from the OpenH264 plugin it
downloads after install; where that is missing (offline machines, some
distributions, some managed installs) there is no H.264 and the page must say
so. The alternative is to also accept VP8 on the receiver (`rtpvp8depay !
vp8dec`, in gst-plugins-good); that is a small, separate change and widens what
the receiver decodes.

Audio: shared tab audio comes as Opus, which the receiver already decodes.

ICE: Chrome may replace its host candidate addresses with random `.local`
names. The receiver gathers its own real host candidates, and the browser's
address is learned from its incoming connectivity checks, so this should work
without resolving those names. **Not verified**; tier 3.

## 5. Serving the page

Today `serve_connection` in `crates/net/openplay-signaling/src/server.rs` does
TLS, then hands the stream straight to `accept_async_with_config`. A plain
`GET /` fails the upgrade and is closed.

**Same port is better** than a second port. The guest accepts one certificate
for one host and port; Firefox's exception would not cover a second port, and a
`wss://` connection cannot show its own warning, so it would just fail. One
port also means one address to show.

What it needs:

- After TLS, read the request head (limit 8 KiB, same 10-second handshake
  timeout). If it is a WebSocket upgrade, hand the buffered bytes and the
  stream to tungstenite; otherwise answer the request.
- Answer only `GET` for a fixed list of files embedded in the binary
  (`index.html`, `app.js`, `pairing.wasm` and its glue). Everything else gets
  404, no directory or file system access. Headers: a strict
  `Content-Security-Policy` (scripts from self, `wasm-unsafe-eval`, `connect-src`
  self), `frame-ancestors 'none'`, `Cache-Control: no-store`.
- Check `Origin` on upgrade: a native sender sends none and is accepted; a
  browser must present this receiver's own origin. Pass "came from a browser"
  up with `IncomingMessage` so the prompt can say so and Remember is not
  offered.
- Page fetches count against `MAX_CONNECTIONS` (16) while they last. That is
  fine for a few files; keep the page small.
- When the browser setting is off, serve nothing and refuse upgrades that carry
  an `Origin`.

A hand-written HTTP responder is a new parser in a process that faces the LAN.
Keep it this small, or use `hyper`, which adds a dependency. The small version
is preferred: it answers a handful of fixed paths and nothing else.

## Work breakdown

Sizes: S is up to 2 days, M up to a week.

| # | Work | Where | Size |
|---|---|---|---|
| 1 | Receiver accepts only H.264 in its answer (recvonly transceiver with codec preferences) plus a tier 2 test feeding a browser-shaped offer | `crates/media/openplay-pipeline` | S |
| 2 | wasm wrapper around `CodeExchange`, built with `wasm-bindgen`; a script that builds it and a CI job that rebuilds and fails if the committed output differs | new small crate, `scripts/` | M |
| 3 | Same-port static files, Origin check, browser flag on `IncomingMessage`, tier 1 tests (paths, size limit, Origin, setting off) | `crates/net/openplay-signaling` | M |
| 4 | The page: name, code entry, share button, `RTCPeerConnection`, H.264 preferred, clear errors (no H.264, share refused, rejected, wrong code) | embedded assets | M |
| 5 | Receiver: setting (off by default), "web browser" on the prompt, no Remember for browser requests, address/QR and full fingerprint on the waiting page | `crates/apps/openplay-receiver` | S to M |
| 6 | Bring-your-own certificate setting | `crates/core/openplay-crypto`, `openplay-common` config | S |
| 7 | Docs: a browser section in `docs/crypto.md` stating option A's limit | `docs/` | S |

About three to four weeks for one person, before tier 3 and 4 testing.

## Before shipping

- Tier 3, one machine: Chrome, Edge and Firefox each load the page after a real
  interstitial click-through, open `wss://`, share a screen, window and tab,
  and the receiver shows it.
- Tier 4, two machines, with a log: a browser on one machine casts to a
  receiver on another, including Stop from both ends and a wrong code.
- A test proves a VP8-first offer gets an H.264-only answer.
- A test proves the prompt for a browser request is labelled and offers no
  Remember, and that a browser request cannot set `paired`.
- The docs and the prompt state the on-path limit of option A in plain words.
- The Allow-then-code rule is unchanged, with the receiver's existing gate tests
  still passing.

## Remaining risks, plainly

- **Without a trusted certificate, an attacker on the network path can take
  over a browser cast**: read the guest's screen and the code, and show their
  own content. Allow limits this to moments when a real guest is being let in.
- Guests are taught to click through a certificate warning.
- Fingerprint comparison (option B) will mostly be skipped.
- Firefox may have no H.264.
- A new HTTP surface on the receiver.
- `.local` ICE candidates, and click-through behaviour for `wss://`, are
  unverified.
- Mobile browsers were not checked. MDN calls `getDisplayMedia` "not Baseline";
  assume desktop browsers only.

## Spike results (verbatim)

All spike code is outside the workspace, in a scratch directory
(`wasm-spike`, `json-spike`, `secure-context`). Machine: macOS, rustc 1.94.0,
GStreamer 1.28.9, Chrome 158.0.8127.108.

### Pairing in wasm

`wasm-spike/src/lib.rs` includes `pairing.rs` with
`#[path = ".../crates/core/openplay-crypto/src/pairing.rs"] pub mod pairing;`
and exports a `BrowserSender` wrapper; `src/bin/receiver.rs` is the native
receiver half; the workspace `Cargo.lock` is copied in so versions match.

```
$ rustup target add wasm32-unknown-unknown
$ cargo build --release --target wasm32-unknown-unknown --lib   # last lines of output
   Compiling getrandom v0.2.17
   Compiling rand_core v0.6.4
   Compiling rand_chacha v0.3.1
   Compiling rand v0.8.8
   Compiling spake2 v0.4.0
   Compiling wasm-spike v0.0.0 (.../scratchpad/wasm-spike)
    Finished `release` profile [optimized] target(s) in 19.93s
```

Resolved versions in the spike's lock: spake2 0.4.0, curve25519-dalek 4.1.3,
getrandom 0.2.17, rand 0.8.8, wasm-bindgen 0.2.130.

Interop, wasm sender half in Node
(`wasm-bindgen --target nodejs`) against the native receiver half:

```
-rw-r--r--  1 …  wheel  193526 Dec 13 02:14 pkg/wasm_spike_bg.wasm
-rwxr-xr-x  1 …  wheel  722554 Dec 13 02:13 target/wasm32-unknown-unknown/release/wasm_spike.wasm
same code, same fingerprint:
receiver accepted sender proof: true; sender accepted receiver proof: true
wrong code:
receiver accepted sender proof: false; sender accepted receiver proof: false
right code, relay's fingerprint:
receiver accepted sender proof: false; sender accepted receiver proof: false
```

Without getrandom's `js` feature:

```
error: the wasm*-unknown-unknown targets are not supported by default, you may need to enable the "js" feature. For more information see: https://docs.rs/getrandom/#webassembly-support
error[E0433]: failed to resolve: use of unresolved module or unlinked crate `imp`
error: could not compile `getrandom` (lib) due to 2 previous errors
```

### Signaling JSON from a page

`json-spike` depends on `openplay-protocol` by path, parses page-shaped JSON and
calls `validate()`:

```
ok   validate=true  {"type":"session_request"
ok   validate=true  {"type":"pairing_response"
ok   validate=true  {"type":"sdp_offer"
ok   validate=true  {"type":"ice_candidate"
ok   validate=true  {"type":"ice_complete"}
ok   validate=true  {"type":"session_end"
```

### webrtcbin answering a browser-shaped offer

`answer_spike.py` (Python GStreamer bindings) builds `webrtcbin` as
`ReceiverPipeline` does (`bundle-policy=max-bundle`, no transceivers), sets it
playing, applies an offer, and prints the answer's video lines. The offers are
hand-written in Chrome's shape (VP8 96, VP9 98, H.264 102 with
`profile-level-id=42e01f;packetization-mode=1`), not captured from a browser.
The third case adds a recvonly transceiver with
`codec-preferences=application/x-rtp,media=video,encoding-name=H264,clock-rate=90000`
first.

```
--- chrome-default-order
m=video 9 UDP/TLS/RTP/SAVPF 96 98 102
a=rtpmap:96 VP8/90000
a=rtpmap:98 VP9/90000
a=fmtp:98 profile-id=0
a=rtpmap:102 H264/90000
a=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f
a=recvonly
--- h264-only-after-setCodecPreferences
m=video 9 UDP/TLS/RTP/SAVPF 102
a=rtpmap:102 H264/90000
a=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f
a=recvonly
--- chrome-default-order, receiver restricts to H264
m=video 9 UDP/TLS/RTP/SAVPF 102
a=rtpmap:102 H264/90000
a=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f
a=recvonly
```

### Secure context in Chrome

A test page served on the machine's LAN address reports `isSecureContext`,
whether `getDisplayMedia` exists, `setCodecPreferences`, and whether H.264 is in
the sender's capabilities. Headless Chrome, self-signed ECDSA P-256 certificate:

```
LAN address: 192.168.1.8
http://LAN-IP:              isSecureContext=false getDisplayMedia=undefined RTCRtpTransceiver.setCodecPreferences=function H264-in-sender-caps=true
https self-signed, no flag: (no page: load refused)
https self-signed, --ignore-certificate-errors: isSecureContext=true getDisplayMedia=function RTCRtpTransceiver.setCodecPreferences=function H264-in-sender-caps=true
```

The flag stands in for the interstitial click-through; the two are not proven
identical.
