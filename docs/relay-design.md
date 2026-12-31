# Reach relay (R2): design and threat model

Card #99. EXPERIMENTAL, off by default. **Slices 2, 3 and 4 are built** (22 Dec
2026): the relay (`tools/openplay-relay`), the client side
(`crates/net/openplay-reach`), and Reach in the receiver and the sender. All of it
is tested in one process on 127.0.0.1 only. It was **never tried between two
networks**, and no video has been sent this way. What was built, and where it
differs from this note, is in [section 19](#19-the-relay-as-built) and
[section 20](#20-reach-in-the-apps-as-built). Every number marked "proposed" is a
choice, not a measurement. Background: [reach.md](reach.md), the R2 entry in
[features-map.md](features-map.md#reach-across-networks) (section "Reach (across networks)"), and
[crypto.md](crypto.md) ("The approval code"). Sections 1 to 18 were written
before any code, as the card asks (`/op-threat-model` first).

## 1. The problem, and the premise

Casting works on a LAN. A sender and a receiver on different networks cannot
find or reach each other: mDNS does not cross networks, and the receiver is
usually behind a NAT with no inbound port. R0 and R1 are meant to solve this for
anyone willing to install a VPN (`docs/reach.md`, "R0" and "R1";
`crates/apps/openplay-receiver/src/window/netaddr.rs`). R2 is for the person who
will not.

**Question the premise: is there a path that dissolves the problem?** Partly.
Tailscale or Headscale already does rendezvous, NAT traversal and (through its
own relays) a fallback for strict NATs, and does it better than a project this
size can. The cost of R2 is a new network service, a new attack surface and an
operations burden. So R0/R1 stay the recommended path, and R2 is justified only
by "no software to install beyond OpenPlay". That is a real but narrow benefit
(for example a teacher at home and a classroom board), and it should be judged
against the cost below, not assumed.

## 2. Options

| | A. No relay: R0/R1 only | B. Signaling relay + STUN (the card) | C. B plus a TURN server for media | D. Tunnel everything (media too) through the relay |
|---|---|---|---|---|
| New service to run | none | one small binary, no database | B plus a TURN server (a separate program, not written by us) | one binary, but it carries video |
| Works when both sides are behind strict NATs | via the VPN's own relay | **No**: STUN hole punching only | Yes | Yes |
| Bandwidth the operator pays | none | a few KB per session (signaling only) | full video bitrate for the sessions that need it | full video bitrate for every session |
| Who sees what | the VPN vendor, if hosted | relay: IPs, ID, timing; STUN server: IPs | B plus TURN: IPs, volume (media is DTLS-SRTP, unreadable) | relay: IPs, volume |
| Fit with the code | exists | needs two small seams (section 6) | B plus TURN config in `webrtc.rs` | needs a media transport OpenPlay does not have; UNKNOWN whether `webrtcbin` here supports ICE over TCP |

**Choice: B as the first and only slice that is built now; A stays the
documented default; C is deferred behind an owner decision; D is rejected.**

- D lost because it forces video through TCP (head-of-line blocking on a lossy
  path), makes every cast cost the operator full bandwidth, and invites the
  relay to become a free video proxy. It also adds a second transport, which
  `features-map.md` ("Rules that every feature shares", Transport: no second
  socket protocol) says must not happen.
- C lost *for now*, not for ever: it is the only thing that makes R2 work on
  strict NATs, but a TURN server is a bandwidth bill and an open-relay risk, and
  the project must not run one without a decision (sections 11 and 17).
- A is not rejected; it is the baseline B has to beat.

**What B cannot do, said plainly.** If either side is behind a symmetric NAT or
carrier-grade NAT, STUN-only ICE will probably fail and the cast will not
connect. I did not find a number for how often that happens in this repo and
will not quote one: UNKNOWN. The UI must say "could not connect directly" and
point to R0, not retry forever. The card's wording ("STUN is used only in this
mode") is kept; TURN is a separate decision.

## 3. Goal and non-goals

Goal: pair a sender and a receiver by a short Reach ID, and forward the bytes of
the existing signaling connection between them, so the unchanged TLS, Allow and
6-digit code run inside it.

Non-goals:

- No accounts, no database, no persistence (IDs live in memory only).
- No media relaying in this design (see option D, C).
- No discovery of receivers, no directory, no listing of IDs.
- No change to the trust model or to `PROTOCOL_VERSION`.
- No unattended or "always allow" mode. Remembered devices skip the code, never
  Allow (CLAUDE.md, "Project status"); that stays true over the relay.
- Not a replacement for R0/R1, not a cloud service, not a video call.

## 4. What the relay can and cannot see

Two TLS layers. The outer one is sender-to-relay and receiver-to-relay
(ordinary `wss://`, a public certificate on the relay). The inner one is the
existing sender-to-receiver TLS, carried as opaque bytes inside the outer
WebSocket's binary messages. The receiver is still the TLS server and still
uses its own certificate (`CertificateManager`, `crates/core/openplay-crypto`).

Can see: both IP addresses, when a receiver parks and for how long, that a
pairing happened, the volume and timing of bytes, and the Reach ID (it is the
rendezvous key).

Cannot see or do (given the inner TLS and the proofs stay unchanged):

- Read signaling or SDP. SDP carries the DTLS fingerprints that bind the media,
  so it also cannot swap the media keys without breaking the inner TLS.
- Alter the cast. Inner TLS gives integrity.
- Impersonate the receiver. A relay presenting its own certificate gets a
  different fingerprint, and the proof in `pairing.rs` is bound to the
  fingerprint each side saw (`docs/crypto.md:389`, "A relay with its own
  certificate gets a different fingerprint and fails"). This is what protects
  the *unpinned* case below.
- Bypass Allow or the code. A relay that opens its own session to a parked
  receiver is just another sender: it still needs a human to press Allow and
  then one guess at a 6-digit code per Allow (`docs/crypto.md`, "What this
  gives"). Unchanged residual risk: roughly one in a million per Allow, same as
  any LAN attacker.

**Pinning.** A discovered OpenPlay receiver is pinned by the `fp` in mDNS;
there is no mDNS across networks. A receiver reached by Reach ID is therefore
the same case as "added by IP": `client_config_unpinned`
(`crates/core/openplay-crypto/src/tls.rs:111`) and the code authenticates it,
as CLAUDE.md describes for `ManualOpenPlay`. Do not make that a fallback path:
Reach needs its own variant (for example `ReachOpenPlay`) so nothing from the
network can switch pinning off. Optional hardening, listed as an owner decision:
let the shared string carry a fingerprint prefix so the sender can pin at least
partially. I did not design this further.

**A weakness the LAN used to cover.** On a LAN, being on the same network is a
weak filter on who can ask for a prompt. Over Reach, anyone who learns the ID can
make a prompt appear on the receiver (not get in, but pop up a dialog with a
sender-chosen name). So the ID must be unguessable (section 5), and the prompt
must say the request came over the internet via a relay, not from the LAN.

## 5. Reach ID

- **Assigned by the relay, never chosen by a client.** This kills squatting and
  vanity IDs.
- **Format:** 10 random characters plus 1 check character, shown as
  `XXXX-XXXX-XXX`, typed case-insensitively with dashes and spaces ignored. The
  alphabet is Crockford's base 32: the digits and letters without `I L O U`. A
  typed `O` is read as `0`, and `I` or `L` as `1`. (This note first asked for 32
  symbols without `0 O 1 I L U`. That cannot be: only 30 are left.) 10 random characters is
  50 bits (arithmetic, not read from anywhere). The check character exists so a
  typo is rejected locally and does not count as a guess against the sender's
  rate limit.
- **Is it a secret?** It is a capability for *asking*, not for *being let in*.
  Entry is Allow plus code. 50 bits is enough to make blind guessing
  impractical under the rate limits in sections 7 and 10, and short enough to read over
  the phone. It is not strong enough to treat as a password and must not be
  described as one.
- **Lifetime (proposed):** valid only while the receiver's parked connection is
  alive, and at most a fixed time-to-live (proposed 15 minutes) before the
  receiver is told to re-park with a fresh ID. IDs are never reused after
  release within the relay's process.
- **One-shot:** the first sender to pair consumes the ID. The receiver parks
  again at once and gets a new ID, displayed. Trade-off: after a Deny, a wrong
  code or a dropped cast the sender needs the new ID. That costs convenience and
  is intended: it makes an ID a ticket for one prompt. (Receivers allow up to
  `max_screens` senders, so each concurrent sender needs its own ID; the number
  of parked IDs per receiver is capped at `max_screens`.)

## 6. Registration and pairing protocol

Receiver dials out and parks; sender connects by ID. Control messages are small
JSON text frames, before the pipe starts; after the splice every frame is
binary and opaque. Names below are proposals.

1. **Receiver:** `wss://RELAY/park`. Relay answers `{"id":"..."}` (and the TTL).
   The connection then idles, kept alive by relay pings. Handshake deadline
   and idle timeout apply from the first byte.
2. **Sender:** `wss://RELAY/connect`, then `{"id":"..."}`. For an unknown,
   expired, consumed or malformed ID the answer is the same single `{"error":"no"}`
   after a fixed delay, so the response does not tell the cases apart.
3. **Splice:** the relay removes the ID, tells the receiver `{"paired":true}`,
   and from then on copies binary frames in both directions. The receiver starts
   the inner TLS handshake as server; the sender as client. The receiver parks
   a new connection.
4. **End:** either side closing closes the other. The relay keeps nothing.

The relay never parses the inner bytes. It does not know the protocol version,
the sender's name or whether Allow was pressed.

**Seams this needs in existing code** (both built in slice 2, see section 19;
the line numbers are from before):

- `SignalingServer` holds a `TcpListener` (`crates/net/openplay-signaling/src/server.rs:197`)
  and `run` calls `listener.accept()` (`run` starts at line 261, the `accept()` call is at line 283). It needs a source of
  already-established streams, plus a per-session synthetic peer address.
  Why: the receiver's busy rules key on the peer address: the cooldown
  (`crates/apps/openplay-receiver/src/net/gate.rs:57`, `:303`, `:312`) and the
  per-IP limit (`server.rs:52`). Behind a relay every sender would share the
  relay's address, so one abusive sender would put everyone through the
  cooldown. The cooldown only refuses, so this is availability, not safety, but
  it must be designed rather than discovered.
- `SignalingClient::connect` dials TCP itself from a URL
  (`crates/net/openplay-signaling/src/client.rs:46`). It needs a way to run the
  same TLS and WebSocket over a stream it is given.

Neither change touches `gate.rs` decisions.

## 7. Byte forwarding

- **Transport:** WebSocket over TLS on 443, so it passes ordinary firewalls and
  proxies. Raw TCP is simpler but is blocked more often. Choose WebSocket.
- **Message cap:** signaling messages are capped at 64 KiB
  (`crates/net/openplay-signaling/src/lib.rs:26`). The relay caps a frame at the
  same value (proposed); anything larger closes the pipe.
- **Idle timeout:** the inner connection sends keepalive pings every 30 s and
  the receiver times out at 120 s (`server.rs:41`, `server.rs:32`). Those are
  inside TLS, so the relay sees only that bytes flow. Relay idle limit must be
  longer than the keepalive interval (proposed 90 s); a shorter one would
  re-create the old 120 s disconnect bug fixed in CLAUDE.md. No overall cast
  time limit (CLAUDE.md: "No time limit on casts by default"), but a byte cap per
  pipe is fine because the pipe carries signaling only (proposed 1 MiB; this
  can only be confirmed against a real session: UNKNOWN).
- **Backpressure:** fixed small buffers per direction, a bounded queue, and no
  unbounded read-ahead. A slow side stalls its own pipe, never memory. If it
  stalls past a timeout the pipe is closed.
- **Limits, per IP and global (proposed values, all configurable):** parked
  connections per IP, concurrent pipes per IP, new connections per minute per
  IP, total parked, total pipes, total bytes per second. Refuse rather than
  queue, as the receiver's own server does (`server.rs:295-300`).
  The same IP-slot idea as `IpSlot` in `server.rs:356-375` can be copied.
- **Pre-pairing phase:** the relay replies with less data than it receives
  (no echo, no verbose errors), so it is not an amplifier.

## 8. Media: how UDP crosses

Signaling crosses the relay; media does not. After the offer and answer,
`webrtcbin` runs ICE and the video flows peer to peer over UDP.

- Both sides gather a server-reflexive candidate from a configured STUN server
  via `WebRtcPeer::set_stun_server` (`crates/media/openplay-pipeline/src/webrtc.rs:130`),
  which today is never called by default (module docs, lines 29-32). In Reach
  mode only, call it. LAN casts keep host candidates only; this must be tested
  (a LAN session must send nothing to a STUN server).
- The format `set_stun_server` expects is the `webrtcbin` `stun-server` URI;
  I read only that the string is passed straight to the property, not the
  accepted syntax: UNKNOWN, check before wiring.
- Candidates are trickled after the session is accepted (CLAUDE.md, flow steps
  3-5), so the other side learns your public address only after Allow and the
  code. That is a good property; keep it.
- **STUN is a third party that learns your IP and that a cast is starting.**
  That is the leak the existing docs refuse for LAN use. In Reach mode it is
  acceptable only because the user opted in and was told (section 9). Which STUN
  server is an owner decision (section 17). Do not run STUN inside the relay in
  slice 1: it is a UDP service with its own reflection risk and I did not
  evaluate it.
- If ICE fails: tell the user, point to R0, stop. Do not fall back silently to
  any server that carries media.

## 9. Privacy rule: nothing leaves the LAN unasked

- Off by default. The relay address is **empty by default**; there is no
  built-in public relay (section 11).
- Turning it on is a deliberate act on each side, with a plain notice before
  first use: "This connects through a relay server you chose. It will see your
  IP address, when you connect and how much data flows, but not what you cast.
  A STUN server will also see your IP address."
- The receiver shows the Reach ID only while Reach is on, and the prompt says
  "over the internet, via a relay".
- Status text for a live cast must not contain "ended", "failed", "stopped" or
  "error" (CLAUDE.md). Relay-specific status must follow that.
- Where config goes (key names, section) is UNKNOWN; see
  [configuration.md](configuration.md) when slice 2 starts.

## 10. Abuse and denial of service

| Threat | Control |
|---|---|
| ID guessing or enumeration to pop prompts on receivers | 50-bit random IDs; identical, delayed answer for every failure; per-IP failure budget with doubling back-off; global failure rate; check character so typos do not count. The receiver-side cooldown does **not** help here, see section 19 |
| Squatting or ID hoarding | IDs assigned by relay; parked connections per IP capped; TTL and re-park; unauthenticated connections must say what they are within a deadline |
| Amplification or reflection | TCP only, no UDP in the relay; replies not larger than requests before pairing; no STUN in the relay |
| Resource exhaustion (sockets, memory, bandwidth) | limits in section 7; bounded buffers; refuse rather than queue; handshake and idle deadlines; byte cap per pipe |
| Relay used as a free proxy for other traffic | binary frames only after a pairing; byte cap; frame cap; idle close. It still can carry arbitrary bytes between two parties who paired, within the cap: accepted residual |
| Prompt spam through a known ID | one-shot IDs; receiver's own one-prompt-at-a-time rule and cooldown (`gate.rs:57` for the cooldown, about `:76-97` for the prompt-already-open refusal) |
| Many senders from one relay IP trip the receiver's per-IP rules | synthetic per-session peer address (section 6) |

## 11. Deployment and who runs it

The project must not operate a free public relay without an explicit decision.
A relay is a bandwidth bill, an abuse-report inbox and a service that has to be
patched. Recommendation: ship the binary and a how-to (a small container or a
systemd unit, TLS either built in with `--tls-cert/--tls-key` or behind a
reverse proxy that is told to trust forwarded addresses), documented as
self-hosted. Teams (a school, a company) run their own. A shared demo relay, if
any, is a separate decision with a named owner, a rate budget and a stated
shutdown date. A built-in default relay address is rejected.

## 12. Logging policy

- Default: counters only (parked, pipes, refusals, bytes). No IP, no ID, no
  names.
- Per-IP state exists only in memory, only as long as the limit window needs,
  and is dropped with the connection.
- A debug level may log a connection event with the ID cut to its first two
  characters and the IP masked; it is off by default and the how-to says it
  should stay off.
- The relay cannot log inner content because it cannot read it; a test asserts
  that no inner-byte content is ever logged (copy the marker approach described
  in `docs/shared-input-threat-model.md`, rows 16-17).
- No ID or IP is written to disk. A crash dump is out of scope: UNKNOWN.

## 13. STRIDE

Existing controls reused: inner TLS pinning logic and fingerprint-bound proof
(`docs/crypto.md`), Allow and one guess per Allow, `Busy` and cooldown
(`gate.rs`). Never weaken them; none of the rows below proposes it.

| | Threat | Existing or new control | Residual |
|---|---|---|---|
| S | Relay (or anyone) pretends to be the receiver | Proof bound to the certificate fingerprint each side saw (`crypto.md:389`); sender refuses `SessionAccept` without the receiver's proof | Pairing without a pinned fingerprint relies on the code; one guess per Allow |
| S | A stranger pretends to be the sender | Allow by a human, then code | One-in-a-million per Allow; sender name is sender-chosen (CLAUDE.md), so the prompt text is untrusted |
| S | Spoof the relay to the user | Outer `wss` with a normal certificate check; operator-chosen address | User typing a hostile relay address: the relay still cannot read or alter the cast |
| T | Alter signaling or media in transit | Inner TLS; media bound by DTLS fingerprints inside signaling | None found at this level; NOT VERIFIED across two networks |
| T | Tamper with the Reach ID | Check character; relay-assigned IDs | A wrong ID is just a failed connect |
| R | Nobody can show who requested a prompt | The receiver sees "via relay", not the sender's address; the relay keeps no logs | Accepted. A receiver cannot attribute abuse by IP in this mode |
| I | Relay learns who casts to whom, when and how much | Cannot be hidden from the relay; stated in the notice (section 9) | Metadata only |
| I | STUN server learns IPs and that a cast is starting | Opt-in, notice, configurable, none by default | Third-party exposure remains |
| I | Peer learns the other's public IP via candidates | Candidates only after Allow and the code | Inherent to peer-to-peer media |
| D | Flood the relay | Section 7 and 10 limits | A determined volumetric attack on the relay host: not fixable inside the program |
| D | Block a receiver's prompt through one ID | One-shot ID; cooldown; `Busy` | A leaked ID gives one prompt attempt |
| D | A malicious relay drops or delays | Cast fails to start or ends | Cannot be prevented; the user falls back to R0 |
| E | Reach is used to turn on anything beyond a cast | None needed: Reach only carries the same session; abilities have their own consent (`docs/roadmap.md`, "Rules for all of them") | Must be re-checked when abilities ride Reach |
| E | A bug in the relay gives code execution on the host | Small crate, no parsing of inner bytes, no `unsafe` (to be enforced), run as a non-root user, no database | Standard hosting risk |

## 14. Crate layout

- `tools/openplay-relay`: the server binary (new top-level folder; it does not
  exist yet, `ls tools` fails). Add to `[workspace] members` in the root
  `Cargo.toml` (currently `crates/` only) so fmt, clippy, MSRV and
  `cross-platform-check` cover it automatically. It must not depend on
  GStreamer, `openplay-pipeline`, the sender or the receiver.
- `crates/net/openplay-reach` (proposed name): the client side used by sender and
  receiver, and the shared control-message types and Reach ID code (so
  generating and checking the ID has one implementation, with unit tests). The
  relay depends on it, not the other way. Create the folder only with its first
  real code (`CLAUDE.md`, "Where the crates live").
- Edits elsewhere: the two seams in `openplay-signaling` (section 6),
  `webrtc.rs` STUN call in Reach mode, a UI toggle and notice in sender and
  receiver, an `openplay-protocol` change only if unavoidable (none planned;
  `PROTOCOL_VERSION` stays).
- Dependencies: reuse the workspace's `tokio` and `tokio-tungstenite`
  (`Cargo.toml:62`) and `rustls` (`Cargo.toml:66`). Run `cargo deny check` for
  anything new.

## 15. Testing

- **Tier 1:** ID generation, alphabet, check character, one-shot and TTL
  logic, rate-limit and cap arithmetic with an injected clock.
- **Tier 2, loopback harness (no second network):** the relay bound to
  `127.0.0.1:0` in-process; a receiver `SignalingServer` fed from a parked
  connection and a `SignalingClient` fed from a connect, in the style of
  `crates/net/openplay-signaling/tests/loopback.rs`. Assertions: the full
  Allow-and-code exchange completes through the relay; a relay presenting its
  own inner certificate fails (copy the intent of
  `crates/core/openplay-crypto/tests/tls_handshake_test.rs`); a wrong ID, a
  reused ID and an expired ID get the same answer; limits refuse; the relay
  never logs inner bytes; a pipe survives longer than the receiver's 120 s idle
  timeout when pings flow (use the test knobs on the server). Media over the
  relay is not in this tier: `webrtc_loopback.rs` already covers WebRTC in
  process, but it proves nothing about NAT.
- **Tier 4, two networks:** cannot be automated. Follow
  `docs/two-machine-test.md` ("Across networks", and a new runbook): two
  different ISPs or a phone hotspot against a home network, with the relay on a
  third host; photograph the Allow prompt and the code, keep the logs. Include
  one pair that is expected to fail (strict NAT) to confirm the failure message.
  `features-map.md` calls this "tier 4b"; I found no definition of "4b" in
  `docs/testing.md`, so the label is used here as that file uses it, UNKNOWN
  whether it is formally defined.

## 16. Delivery slices

1. **This note**, reviewed, plus the owner decisions below. No code.
2. **`openplay-reach` types and the relay core** with tier 1 and 2 tests; no UI.
   Seams in `openplay-signaling` (small, gated by a test that existing
   `loopback.rs` still passes unchanged).
3. **Receiver side:** park, show the ID and notice, one-shot re-park, prompt
   wording "via relay".
4. **Sender side:** enter the ID, `ReachOpenPlay` variant (unpinned, code
   required), and the STUN call in Reach mode.
5. **Docs and a self-host how-to**, and the first tier 4 run (two networks).
6. **Only if decided:** TURN (option C), with its own threat model update.

Each slice is its own branch and PR. Labels in the UI and docs stay
"EXPERIMENTAL, not tried across real networks" until slice 5 has a log and a
photo (`AGENTS.md`, "Verify").

## 17. Owner decisions (with recommendations)

| # | Decision | Recommendation |
|---|---|---|
| 1 | Build R2 at all, or stay at R0/R1 | Build slice 2 as an experiment; keep R0/R1 as the documented default |
| 2 | Does the project run a public relay | No. Self-host only; any demo relay is a separate, dated decision |
| 3 | Which STUN server | None by default; the operator or user sets one. Project-run STUN: no |
| 4 | TURN (strict NATs) | Defer; revisit after a tier 4 run shows how often STUN-only fails |
| 5 | ID shape and one-shot | 10+1 characters, one-shot, 15-minute TTL (all proposed) |
| 6 | Carry a fingerprint prefix in the shared string for partial pinning | Yes if it stays short enough to type; otherwise code-only, as for add-by-IP |
| 7 | TLS built into the relay vs. behind a proxy | Built in, plus documented proxy mode |
| 8 | Crate name and location | `tools/openplay-relay` and `crates/net/openplay-reach` |

## 18. Not verified

- Nothing was built or run; no command output is quoted.
- Proposed numbers (ID length, TTL, caps, timeouts, byte cap) are choices, not
  measurements. The values read from the tree are cited with `path:line`.
- Whether `webrtcbin` here accepts an ICE-over-TCP candidate, and the accepted
  `stun-server` URI form: UNKNOWN.
- How often STUN-only ICE fails in the field: UNKNOWN.
- Whether the sender can remain unpinned without the receiver's prompt changing
  (the prompt text lives with the receiver window, not read for this note).

## 19. The relay as built

Messages, one JSON text frame each. `/park`: the relay sends
`{"parked":{"id":"XXXX-XXXX-XXX","ttl_secs":900}}`. `/connect`: the sender sends
`{"id":"..."}`. Then `{"paired":true}` goes to **both** sides, because the sender
too must know when the pipe starts, and everything after it is binary. Otherwise
`{"error":...}`:

- `"no"`: the ID is unknown, used, expired or malformed. One answer, always the
  same time after the request.
- `"busy"`: a limit or the back-off. Decided **before** the ID is looked up, so it
  tells nothing about the ID and does not use it up.
- `"expired"`: only to a parked receiver whose time is over. It has to park again.

**Seams.** `SignalingServer::stream_feed` gives a `StreamFeed`, and
`SignalingClient::connect_over` takes a stream. A message from a fed connection has
`IncomingMessage::via_feed` set; that flag, and never an address, says that it came
through the relay. Each fed connection also gets an address of its own from 100::/64
(RFC 6666), only so that connections are counted apart. A host on the LAN can take
such an address, so a TCP connection from that block is refused. At most 8 of the 16
connections can be fed ones, so a hostile relay cannot lock out the LAN.

**What that costs.** An address of its own per session means the receiver's
cooldown never hits a relayed sender twice. Section 20 says what takes its place.

**Limits.** All are options of the binary (`--help`), with defaults which are
choices. "Per address" is an IPv4 address or an IPv6 /64. Things to know:

- A customer can have a whole IPv6 /56 or /48, so all /64s of one /48 together have
  a limit too: `--ipv6-site-factor` (4) times the one per address. It covers
  connections, new connections, parked receivers, pipes and wrong IDs. Someone with
  many /48s, or many IPv4 addresses, can still fill the relay.
- Very many wrong IDs in a minute, from everyone together, only log a warning and
  count in `guessing_alarms`. Section 10 asked for a global limit. That would be a
  switch with which anyone can turn the relay off for all others. The waiting time
  per address stays.
- An upgrade with an `Origin` header gets 403. Only browsers send one, and a web
  page could use its visitors' browsers to guess IDs.
- An ID is valid for a day at most. A client refuses a relay which says more.
- Only frames count as life, and each side must be heard within the idle limit.
- The byte cap of a pipe (1 MiB) also counts 6 bytes per frame. By arithmetic, not
  by measurement, the keepalive pings alone use it up in about 68 hours. The cast
  then loses its signaling connection. Raise `--max-pipe-kib` for longer casts.
- "Never reused" (section 5) is by chance, not by a list: a new ID is checked only
  against live ones, and a repeat among 2^50 is next to impossible. A list of all
  used IDs would grow without end.
- Over the total byte rate pipes get slower, they are not closed.

**TLS.** With `--tls-cert` and `--tls-key`. The files are read at the start only:
after renewing the certificate restart the relay, which ends the casts running
through it. Without TLS the relay starts only on a loopback address or with
`--trusted-proxy`. Clients check the relay's certificate against the system's
trusted ones, and take `ws://` only for a loopback IP address.

**Behind a reverse proxy.** `X-Forwarded-For` is ignored unless `--trusted-proxy IP`
names the proxy. Then connections from any other address are refused, and the
**last** address of the header is the client. The operator must ensure that:

1. The proxy itself adds the address it sees as the last entry, or replaces the
   header, on every request. If it passes on what the client sent, clients choose
   their own address and all limits per address are void. If there is no header,
   the relay refuses the request with 400.
2. There is exactly one proxy. With two in a row the last entry is the inner proxy,
   and all users share one limit.
3. Nobody else can use the proxy's address, such as other programs on the same host
   when it is 127.0.0.1.
4. The path from proxy to relay is private if it is not TLS. Whoever reads it sees
   IDs and addresses, not what is cast.
5. The proxy forwards WebSocket upgrades, does not close idle connections before
   the relay does (90 s), and does not log client addresses if you promise that.

**Logging.** Counters every five minutes. `--verbose` adds events with the first two
characters of an ID. No address is logged at any level (this note allowed a masked
one). `RUST_LOG` is not read, because the WebSocket library prints whole frames at
trace level.

**Open points.** The fingerprint prefix (decision 6) is not built. A client behind an
HTTP proxy which it must use cannot connect.

## 20. Reach in the apps, as built

**Receiver** (`crates/apps/openplay-receiver/src/net/reach.rs`, `window/reach.rs`).
Off at every start. The button under "More" on the waiting page opens the notice of section 9
with two empty fields, relay and STUN server; `reach_relay` and
`reach_stun_server` in `config.toml` only fill them in. It is not offered in room
mode, where a passer-by could press it.

- It holds **one** place at the relay, not `max_screens`. Several IDs on the screen
  are confusing, and there is one prompt at a time anyway. None while the screen is
  full.
- After an ID is used, no new one is asked for until that sender is let in, refused
  or gone (or two minutes passed). After a refusal, or a fault, the next ID comes
  after 10 s, and the wait doubles up to 2 minutes. A cast which was let in, or an ID
  which expired unused, starts it again. So a relay which hands out our ID cannot
  bring the prompt back at once after every Deny, and senders on the LAN get their
  turn. `gate.rs` decides as before.
- The prompt and the code page say that the request came over the internet through
  a relay and not from this network. The prompt has no "Remember this device".
- **Nothing remembered over Reach, on the receiver too** (`gate.rs`,
  `handle_decision`): a relayed request always gets a new code, even if it says it
  is remembered and a secret is stored for its id, and Remember is forced off. So a
  copied `paired-receivers.json` plus a Reach ID does not skip the code.
- While Reach is off, a request through the relay is refused with `Busy`, also from
  a pipe handed over just before. Turning it off refuses a relayed request on screen.
- **For every sender, on the LAN too:** a connection raises one prompt in its life.
  Withdrawing a request (`SessionEnd`) closes the connection, as a refusal does, and
  once the receiver has closed a connection nothing more from it is passed on.
  What this buys differs:
  - A **relayed** sender cannot ask again on the same pipe. A new request needs a new
    ID, which comes only after a wait that grows with each refusal (see above).
  - A sender **on the LAN** can still withdraw and ask again, under another name, by
    opening a new connection; there is no wait after a withdrawal, only after a
    refusal (the cooldown). Adding one would change LAN behaviour and is left to the
    owner to decide. A LAN sender is also limited by being on the same network.
- A refused relayed sender gets no cooldown entry: its address never comes back,
  and the entries would push out the ones of LAN senders.
- If Reach is turned off while a relayed request is waiting, Allow and even the
  right code refuse it (`handle_decision`, `handle_code_answer`). The flag goes
  first, the command that clears the prompt follows, so the order does not matter.
- Turning Reach off gives up the ID and forgets the STUN server. A cast which came
  through the relay carries on, and the window says so.

**Sender** (`crates/apps/openplay-sender/src/casting/openplay/reach.rs`,
`app/reach_dialog.rs`). "Not listed?", "On another network" asks for the ID, the relay and optionally a
STUN server, and casts once. A typing mistake is found before anything is sent.

- `CastRoute::Reach` is a type of its own, made only from typed text. It has no
  fingerprint, and the direct route has no STUN server, so neither can turn into the
  other because of something the network says.
- **Remembered devices:** over Reach nothing remembered is used and nothing is
  remembered. Allow and the code are asked for every time. The proof with a
  remembered secret would be safe here too, but a cast from another network should
  need somebody who reads the code from the screen.
- No reconnect. The ID is used up, so any end is final and says to ask for a new one.
- The name check (`SignalingMessage::validate`, `check_name`) runs for relayed
  connections as for any other: both go through the same `serve_connection`.
- The ID is not saved, not in the list of receivers, and not in the log. Below the
  level info the apps never log what the WebSocket library prints, whatever
  `RUST_LOG` says.

**STUN.** Only for a relayed session and only what the user typed. The form is
`stun://host:port`, as `gst-inspect-1.0 webrtcbin` says and GStreamer's `nice.c`
checks; port 3478 if there is none. `webrtcbin` hands the host to libnice. libnice
0.1.21 looks up names, 0.1.18 and 0.1.19 do not (read in their sources): there, give
an IP address. IPv6 addresses are not accepted. **Without a STUN server only the
addresses of the computers themselves are tried, so two homes behind ordinary
routers will most likely not connect.**

**No direct way.** If the video has no connection 30 s after the sender was let in
(40 s at the receiver), the cast ends, says that it could not connect directly, and
points to the VPN way (R0).

**Not built:** a command line option for the ID, which would put it in the shell's
history.
