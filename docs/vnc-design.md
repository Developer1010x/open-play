# VNC in OpenPlay: design note

Status: **slices 0, 1 and 2a are built** (view-only RFB client core, `crates/protocols/openplay-vnc`,
tested in-process only; **never tried against a real VNC server**). Everything after
slice 2a is design only. Written 14 December 2026; slice 0 result added below.
Location: `docs/` has no `design/` or `adr/` folder; design notes are flat files
(`docs/airplay-receiver-design.md`, `docs/browser-sender.md`), so this one is too.
Move it if the owner wants a folder.

Grounding: `AGENTS.md` and `CLAUDE.md` read. Crate facts below come from the
crates.io API on 2026-12-14. Anything not checked is marked UNKNOWN.

## The two requests

- **A. VNC viewer.** The OpenPlay receiver (or PC app) connects out to a VNC (RFB)
  server and shows its screen. View-only first. Relates to the Remote View backlog
  row (`docs/roadmap.md:52`, `docs/features-map.md:281`).
- **B. VNC server in the receiver.** An ordinary VNC client (a phone app) connects
  to the receiver and the receiver shows its screen.

Direction names are confusing: in A the receiver is the RFB *client* and the remote
machine is the *server*. In B the receiver is the RFB *server* and the phone is the
RFB *client*, yet in OpenPlay terms the phone is the "sender". And the RFB roles
are inverted from what B sounds like: **a VNC client does not send its screen.** A
VNC client views and controls a server's screen. A phone running a VNC *client*
app has no screen to offer through RFB.

## Questioning the premise

1. **B as worded does not work with RFB.** Phone VNC apps are viewers. For the
   receiver to show a phone's screen, the phone must run a VNC *server*
   (rare on iOS, which has none; on Android only via apps such as a root or
   MediaProjection-based server). That is direction A (receiver connects out to
   a server the phone exposes), not B. Real B means a VNC *server* in the
   receiver, which shows the *receiver's own screen* to phone viewers. That is
   "Remote View of the receiver", needs capture of the receiver's desktop (not
   something the receiver has today; the receiver is a window that paints
   frames), and is input-adjacent. The owner must confirm which is meant (open
   decision 1). Everything below assumes the literal ask is wanted anyway:
   the receiver listens, a VNC peer connects, and a framebuffer flows *to* the
   receiver. RFB cannot carry that direction in the protocol: the server sends
   `FramebufferUpdate`, the client never does. The only way a "client" provides
   pixels is the **reverse connection** convention ("listening viewer", the server
   dials the viewer, usually port 5500). So the only workable literal B is: the
   receiver is an RFB *client* that *listens* on 5500 and a VNC *server* on the
   phone or PC dials in. That is the same code as A plus a listener.
2. **So A and B collapse into one RFB client**, with two ways to start the TCP
   connection (we dial, or we listen). That is the simplification: one crate, one
   decoder, one tile source. B-as-"ordinary client apps connect" is dropped
   unless open decision 1 says otherwise.
3. **Is VNC needed at all?** OpenPlay already casts between OpenPlay machines,
   and a browser sender is designed (`docs/browser-sender.md`). VNC adds reach to
   machines that run a VNC server already (Linux x11vnc/wayvnc, macOS Screen
   Sharing, Windows TightVNC/RealVNC, Raspberry Pi). That is real value for a
   classroom or a kiosk, and it needs nothing installed on the target. Keep it,
   but as a view-only source.

## Existing receiver facts this must fit

- Tiles: `Tile { id: ConnectionId, sender_name, frame: SharedFrame, .. }`
  at `crates/apps/openplay-receiver/src/net/mod.rs:85`. `SharedFrame` is a
  `Mutex<FrameSlot>` of `VideoFrame { width, height, rgba }` plus a sequence
  counter (`net/mod.rs:75`, `crates/media/openplay-pipeline/src/receiver_pipeline.rs:24`).
  The window uploads when the sequence changes (`window/video.rs:486`,
  `fill_image` at `window/video.rs:497`). **A VNC source only has to write RGBA
  into a `FrameSlot` and bump the sequence.** No GStreamer, no egui change.
- `ConnectionId` is minted by the signaling accept loop; its constructor is
  `for_test` only (`crates/net/openplay-signaling/src/server.rs:72-84`). A VNC
  source needs a way to get an id that cannot collide (open decision 5).
- The gate (`net/gate.rs`): a request on a connection with a prompt is ignored
  (`gate.rs:46-52`); a source in cool-down is refused (`gate.rs:56-62`); full
  screen gets `Busy` (`gate.rs:68-74`); an open prompt gives `Busy`
  (`gate.rs:92-98`). The prompt name is the sender's, so security relevant.
- Code: `generate_code()` and SPAKE2 in `crates/core/openplay-crypto/src/pairing.rs:46`.
  Policy is in `docs/crypto.md:373` ("The approval code").
- The sender-side name cleaner is `sanitise_display_name`
  (`crates/apps/openplay-sender/src/casting/openplay/identity.rs:16`), using
  `is_hidden_char` from the sender crate. The receiver also validates names
  (rejects empty, long, control characters). Reuse the same rule, do not write a
  third copy (open decision 6: move it to `openplay-common`).

## 1. RFB client implementation: options

Candidate crates (crates.io, 2026-12-14):

| Crate | Version / last release | Licence | MSRV declared | Role | Notes |
|---|---|---|---|---|---|
| `vnc-rs` | 0.6.1, 2026-11-12 | MIT OR Apache-2.0 | none (UNKNOWN) | **client** | ~2.6M downloads, ~670k recent, repo `HsuJv/vnc-rs`, created 2022. Deps: tokio, flate2, aes, md-5, num-bigint, futures, async_io_stream, getrandom (+ wasm-bindgen-futures on wasm) |
| `rustvncserver` | 2.2.1, 2026-02-09 | Apache-2.0 | **1.90** | server | ~7.7k recent downloads, young; MSRV 1.90 exceeds our 1.88 |
| `rfb-encodings` | 0.1.7, 2026-02-09 | Apache-2.0 | **1.90** | encodings (server side) | same author as `rustvncserver` |
| `rfb` (Oxide) | 0.1.0, 2022-05-02 | MPL-2.0 | none | mostly server | stale, one release |
| `vnc` (whitequark) | 0.4.0, 2016-08-29 | UNKNOWN (not checked) | none | client | abandoned |
| `libvnc` / `gvnc` | 0.1.5 / 0.7.0 | not checked | n/a | C bindings (libvncclient, gtk-vnc) | add a C dependency; CLAUDE.md warns C deps break the cross-platform check |

Licence check (as first written, **superseded**: a `deny.toml` and a cargo-deny
CI step now exist, see "Slice 0 result"). The workspace is `GPL-3.0-or-later`
(`Cargo.toml:24`). MIT/Apache-2.0 crates are compatible with GPL-3.0. MPL-2.0 is
too, but adds file-level obligations. So the licence is not the blocker.
MSRV: `vnc-rs` declares none; **measured in slice 0: it builds and passes its
tests under 1.88.0.** `rustvncserver` and `rfb-encodings` fail the 1.88 floor as
published.

What `vnc-rs` implements (from my reading of its README, **not verified against
the 0.6.1 source**): async tokio client, VNC Auth and (I believe) no-auth,
Raw, CopyRect, Zrle, Tight-family and cursor pseudo-encodings, a pixel-format
conversion step, and a WebAssembly target. Verify the encoding list and that it
exposes an incoming byte stream abstraction (it uses `async_io_stream`, which
suggests it takes any `AsyncRead + AsyncWrite`: needed for TLS and for the
listening mode) before committing. UNKNOWN today.

### Options

**Option 1: depend on `vnc-rs`, wrap it in a new `openplay-vnc` crate.**
- For: least code; actively maintained (release a month ago); permissive
  licence; real-world use; gets the decoders (the hard, bug-prone part).
- Against: unknown MSRV; takes a pre-1.0 API that moves; it parses data from an
  untrusted network peer, so a decoder bug is remote input to our process
  (memory-safe Rust limits this to panics and unbounded allocation; we must set
  limits ourselves); no VeNCrypt (UNKNOWN; assume not); single maintainer.
- Mitigation: wrap behind our own `RfbSource` trait so the crate is swappable.

**Option 2: write our own RFB client** (RFC 6143: handshake, ServerInit,
`SetEncodings`, `FramebufferUpdateRequest`, Raw, CopyRect, then Zlib).
- For: total control of limits, TLS stream, allocation caps, logging; no
  dependency risk; Raw+CopyRect is small (a few hundred lines).
- Against: we own every parser bug; Zlib/ZRLE/Tight are another ~1-2k lines and
  the compatibility testing against real servers is the expensive part; Raw-only
  is unusably slow over Wi-Fi at 1080p (about 8 MB per full frame).
- Verdict: fine for a first slice, expensive to finish.

**Option 3: bind a C library** (`libvncclient` via `libvnc`, gtk-vnc).
- Rejected: adds a native dependency and a C parser of hostile input; CLAUDE.md
  already flags C-dependency pain on the macOS/Windows job.

**Option 4 (the "dissolve" path): do not implement VNC; run a VNC client
process** (e.g. `vncviewer`) and capture its window. Rejected: no tile
integration, no consent gate, depends on what is installed.

### Choice

Start with **Option 2 for the protocol skeleton and Raw+CopyRect** *and* a spike
that tries **Option 1** in slice 0, then pick by evidence:
- if `vnc-rs` builds on 1.88, accepts a custom stream (for TLS/listening) and
  decodes Tight/ZRLE correctly against two real servers, **take Option 1**;
- else Option 2 and add Zlib then ZRLE ourselves.
Hide the choice behind `trait RfbSource` so the app code is the same either way.
Why not decide now: the two facts that decide it (MSRV, custom stream support)
are UNKNOWN and cost a half day to learn. Option 3 and 4 lose outright.

### Slice 0 result (measured 15 December 2026)

**Decision: use `vnc-rs` 0.6.1** as the protocol engine, wrapped by `openplay-vnc`
(which owns the limits, the compositor and the public API, so the engine stays
swappable). Own client not written. The four questions, each checked:

| Question | Result | Evidence |
|---|---|---|
| Builds on the CI MSRV 1.88? | **Yes** | `cargo +1.88.0 check -p openplay-vnc` and `cargo +1.88.0 test --locked -p openplay-vnc` both finish clean (21 + 7 tests pass) |
| Takes a caller-supplied stream? | **Yes** | `VncConnector::new(stream)` is generic over `AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static` (`src/client/connector.rs`); the tests drive it over `tokio::io::duplex`. TLS or a reverse-connection socket fits the same way |
| Which encodings does it really decode? | Raw, CopyRect, Tight (as JPEG events: needs a JPEG decoder we do not have), TRLE, ZRLE, Cursor, DesktopSize, ExtendedDesktopSize, LastRect (`src/config.rs` `VncEncoding`). **No** Zlib (6), Hextile, RRE | Source read; only Raw, CopyRect and DesktopSize are asked for and tested in slice 1 |
| `cargo deny check` still green? | **Yes** | `advisories ok, bans ok, licenses ok, sources ok` with `vnc-rs` added |

Facts that decided it or that the wrapper must live with:

- It is not the README-only crate this note first assumed. 0.6.1 has hard limits
  of its own (`src/limits.rs`): 8192 per side, 8 294 400 pixels, 4096-byte
  name and reason strings, 1 MiB clipboard text; every rectangle (and CopyRect
  source) is checked against the framebuffer before data is read.
- New dependencies in the lock: `vnc-rs`, `futures`, `async_io_stream`,
  `tokio-stream`, `tokio-util`, `md-5` (all licences allowed by `deny.toml`).
  VNC Auth's DES is **implemented inside `vnc-rs`** (`src/client/security/des.rs`),
  so no DES crate was chosen. The DES output is checked in our tests against an
  independent OpenSSL computation.
- The engine does not convert pixels: it sends our `SetPixelFormat` (32-bit,
  red shift 0) and passes the bytes through. We force alpha to 255.
- It reports **no end-of-update marker**. A frame may be published between two
  rectangles of one server update, and a per-update rectangle cap cannot be
  enforced; `Limits::max_rects_per_window` caps a rate instead.
- **A stream that ends mid-message looks like a clean disconnect** to the
  engine (`output.rs` drops `UnexpectedEof`), so `Error::Closed` covers both.
- A server that offers both None and VNC Auth gets None (the engine's order).
  Any other security type (TLS, VeNCrypt, RSA-AES, ARD without credentials) is
  refused. Our `Options` never passes ARD credentials.
- It logs `ServerCutText` at `trace!` level and decodes into its own `VncEvent`
  values whose derived `Debug` prints pixel bytes. `openplay-vnc` never logs or
  formats an event, and enables no `tracing` subscriber.
- Single maintainer, pre-1.0 API: the wrapper's `Viewer` is the only type the
  rest of OpenPlay should see.
- **Not done in the spike:** no real VNC server was available on the build
  machine (no x11vnc, Xvnc, TigerVNC or wayvnc installed), so the engine was
  never run against one. That is the remaining tier 3 check for slice 2.

## 2. Encodings, in order

1. **Raw** (0) and **DesktopSize** pseudo (-223): enough to show anything.
2. **CopyRect** (1): cheap, large win for window moves and scrolling.
3. **Zlib** (6) then **ZRLE** (16) (or **Tight** (7) if `vnc-rs` provides it
   correctly): the real bandwidth win. Tight needs JPEG decoding; ZRLE needs only
   zlib (`flate2`, already a transitive dependency of `vnc-rs`; it is not in the
   workspace today: UNKNOWN, check `Cargo.toml` before adding).
4. Not wanted: Hextile and RRE (old servers only), H.264 (non-standard
   extension), cursor pseudo-encodings (draw no remote cursor in slice 1; a
   later slice).

Limits to enforce in either option (the server is untrusted): maximum
framebuffer size (e.g. 8192x8192 and total pixels), maximum rectangle count per
update, maximum decompressed size per rect, a cap on the name string and the
reason string lengths, a zlib bomb guard, and a rect must lie inside the
framebuffer. All values are proposals.

## 3. How frames reach egui

`openplay-vnc` decodes into an RGBA buffer of the framebuffer size and publishes
a `VideoFrame` (`receiver_pipeline.rs:24`) into a `FrameSlot` (`net/mod.rs:75`)
and bumps `sequence`, the same contract GStreamer uses. Details:

- Throttle to the window rate (publish at most ~30 per second, merge dirty
  rectangles; a full copy of a 1080p RGBA frame is 8 MB, so copy only when
  there is a change).
- RFB pixel format is requested as 32 bpp little-endian true colour in RGBA
  byte order (red shift 0), so no per-pixel swizzle; if the server refuses,
  convert.
- The receiver builds a `Tile` for it with `counters: None`, `audio: None`,
  `audio_only: false` (all three fields exist: `net/mod.rs:85-97`). View-only
  needs no window change beyond a label such as "VNC" on the tile; whether
  drawing/annotation (`window/annotate.rs`) applies is open (it draws locally
  over the tile, so it should work).
- `openplay-vnc` itself must not depend on `openplay-pipeline` (a GStreamer
  crate) or egui. It exposes its own `Frame { width, height, rgba }` and the
  receiver converts. This keeps it testable and inside the cross-platform CI
  job (which excludes `openplay-pipeline`, CLAUDE.md).

## 4. Where the code lives

- New crate **`crates/protocols/openplay-vnc`** (beside `openplay-dlna`,
  `openplay-miracast`). Manifest like `crates/protocols/openplay-dlna/Cargo.toml`:
  all keys `workspace = true`.
- Register the path **only** in the root `Cargo.toml` (`members` list and
  `[workspace.dependencies]`, per CLAUDE.md). New third-party crates
  (`vnc-rs`, `flate2` if needed, `des` if VNC Auth) are declared once in
  `[workspace.dependencies]`.
- Consumer: `openplay-receiver` (a `net/vnc.rs` that owns the consent and tile
  plumbing). The PC app uses the receiver as a library, so it gets it for free.
- Declare only what is used; drop unused declarations (CLAUDE.md).
- No change to `openplay-protocol`, so `PROTOCOL_VERSION` (2) is unchanged:
  VNC is a separate wire, not a `SignalingMessage`.

## 5. Security

Read `docs/crypto.md:373` first. The standing rule: **Allow, then the 6-digit
code; remembered devices skip the code, never Allow; no timeout accepts; a prompt
or code is exclusive; a second sender gets `Busy`; ending one sender never clears
another's prompt.** Nothing below may weaken it.

### A (receiver connects out)

The user types the address and picks "view this screen". There is no inbound
party, so Allow is not applicable in the sense of a remote asking to be shown;
the local user's act is the consent. It still must not become a way to expose
the receiver to a stranger:
- Outbound only; the address is user-entered (as a "manual OpenPlay receiver" is
  today); never auto-connect to something discovered via mDNS (`_rfb._tcp`)
  without the user selecting it. Open decision 3 on discovery.
- View-only: send no `KeyEvent`, `PointerEvent`, `ClientCutText`. Do not
  request the clipboard (`ServerCutText` is read and dropped, size capped).
- The VNC password the user types is held in memory, not stored in v1, not
  logged, zeroised on drop where practical.
- Plain RFB sends the screen in the clear (VNC Auth is DES of a challenge, a
  8-character password, trivially cracked offline from a sniffed exchange).
  Show an "unencrypted" label on the tile for such servers; recommend an SSH or
  VPN tunnel (`docs/reach.md`) for anything beyond a trusted LAN. UNKNOWN: whether
  `vnc-rs` supports VeNCrypt/TLS; if not, TLS is a later slice.

### B (something connects in to the receiver)

Two literal shapes; both go through the same gate:

**B-listen (the receiver listens for a reverse connection).** A VNC server
dials our port (default off; 5500 by convention). **B-server** (the receiver is
an RFB server for viewers) is out of scope here, see premise 1.

How "ordinary VNC clients" could map onto Allow+code, if the owner wants a VNC
server in the receiver (open decision 1), because RFB has no slot for SPAKE2:

1. TCP accept. Apply the gate **before speaking RFB**: cool-down, `max_screens`,
   exclusive prompt (`Busy`). RFB has a legal way to refuse: in the security
   handshake send zero security types plus a reason string ("busy"), so the
   client shows the reason. Same refusal order as `gate.rs:56-98`.
2. Send the RFB version, then **hold** the connection before offering security
   types, raise `Status::PendingConsent` with a receiver-made name:
   **"VNC client at <ip>"**. The client sent no name (RFB gives none before
   auth), so there is no sender-chosen string to sanitise: that is a
   gain. The IP is the socket's peer address, not data from the client. If a
   later slice shows a name (from the TLS client certificate, or the viewer's
   `ServerName` for case A), it goes through the sanitiser above.
3. Hold with **no timeout that accepts**. A timeout may only refuse (close the
   socket, set the cool-down). UX cost: many phone apps give up after
   10-30 s; the user must press Allow fast. That is acceptable and honest.
4. On Allow, show the 6-digit code (`generate_code()`, `Status::ShowingCode`),
   offer security type, and use the **code as the VNC password**. One
   attempt: a wrong response ends the connection and spends the Allow. The
   check is constant-time. The same code is never accepted twice.
5. No remembered devices: a VNC client has no stable authenticated identity, so
   every connection is Allow then code. (This is stricter than OpenPlay's own
   path and is by design.)

**What the mapping loses, said plainly.**
- Standard VNC Auth is DES over a 16-byte challenge. An eavesdropper who sees
  one exchange can brute-force a 6-digit code (10^6 candidates) offline in
  milliseconds. SPAKE2's "a recording cannot be searched offline"
  (`docs/crypto.md:385`) **does not hold**. What saves part of the situation:
  the code is single-use and is spent when the real client uses it, so a passive
  sniffer learns a dead code. An **active** man in the middle who answers
  first, with the receiver's Allow already pressed for what looks like a
  legitimate "VNC client at 192.168.1.5" prompt, can win. And the screen
  data crosses the LAN in clear in any case.
- The receiver certificate pinning that stops a relay (`docs/crypto.md:357`)
  is absent: VNC clients do not pin.
- So **plain VNC Auth is not acceptable by default.** It is an explicit opt-in
  ("Allow old VNC viewers without encryption") with a warning, off by default,
  and the prompt says "unencrypted".

**VeNCrypt (security type 19)** gives TLS plus a username/password
sub-type (TLSPlain, subtype 259) or x509 sub-types. Our code would be the
password inside TLS with the receiver's self-signed certificate (`tls.rs`
server config, already used by signaling). This removes the sniffing problem
(screen and code are encrypted). It does **not** give mutual authentication
unless the client pins the certificate: a MITM terminating TLS learns the code
in plaintext and relays it once. Weaker than SPAKE2 and only as good as the
human checking the prompt's IP. Which phone apps speak VeNCrypt is UNKNOWN
(TigerVNC does; others not verified).
RFB over TLS (anonymous TLS, type 18, 258) is rejected: no authentication.
Recommended order: **VeNCrypt TLSPlain only, plain VNC Auth behind an opt-in.**
Stay honest in the UI: this path is weaker than OpenPlay-to-OpenPlay.

Other rules:
- **No input injection in the first slice, in either direction.** A and B-listen
  send no input to the remote; a VNC server in the receiver must discard every
  `KeyEvent`, `PointerEvent` and `ClientCutText` and never create a virtual
  input device. Input later is its own card and rides the shared-input threat
  model (`docs/shared-input-threat-model.md`: session-only grants, take-back, no
  remember).
- **LAN only, no STUN.** Listen on the interface chosen by the user; default
  off; do not open a port on a router (no UPnP/NAT-PMP); VPN reach is via the
  existing note (`docs/reach.md`).
- **Privacy.** No framebuffer bytes, pixel values, clipboard text, passwords
  or codes in logs, `Debug`, or error values; logs carry sizes, counts, the
  encoding id and the peer IP only. Add a hygiene test like
  `tests/shared_input_hygiene.rs` (scan source for forbidden formatting) and a
  marker-byte `Debug` test. Screen content is never written to disk; no
  recording; no screenshots in test fixtures except synthetic ones.
- **Resource limits.** One RFB session is bounded (maximum rect, memory, update
  rate); a listener accepts at most one un-gated connection at a time and
  closes extras immediately; handshake has a deadline that only closes.
- **Status text** for a live VNC tile must avoid "ended", "failed", "stopped"
  and "error" (CLAUDE.md).

## 6. STRIDE sketch

Scope: B-listen / a VNC server in the receiver, and the client in A. Controls
refer to the sections above. Not reviewed externally.

| | Threat | Control | Residual |
|---|---|---|---|
| S | A LAN host connects as someone else, or a MITM relays the code | Allow shows peer IP; VeNCrypt TLS; code single-use; one guess per Allow | Active MITM can relay the code over TLSPlain (no client pinning). Documented, weaker than SPAKE2 |
| S | A fake VNC server in A (hostile server, wrong host) | User chooses the address; tile shows host and "unencrypted"; no auto-connect from mDNS | Plain RFB cannot prove the server's identity |
| T | Frames altered on the wire | VeNCrypt TLS, otherwise none | Plain VNC has no integrity: opt-in only |
| T | Hostile server sends malformed rects | Bounds checks, size caps, zlib bomb guard, decoding into a fixed buffer; fuzz or table tests with malformed input | Decoder bugs in a dependency (`vnc-rs`): UNKNOWN |
| R | No record of who was let in | Log peer IP, decision, time (no content, no code) | No signing |
| I | Screen content or code in logs or `Debug` | Fixed-text `Debug`, hygiene test, no payload in errors | Screen is visible on the monitor by design |
| I | Passive sniffing of plain RFB or VNC Auth | Plain refused by default; opt-in with a warning | Opt-in users are exposed |
| I | A VNC server reads our clipboard or we leak it | View-only: client sends no `ClientCutText` | None in slice 1 |
| D | Many connects flood the receiver or spam Allow prompts | Gate first; cool-down per source (it only refuses); exclusive prompt gives `Busy`; one pending handshake; bounded rects, memory and rate | A LAN host can still keep the cool-down active for its own IP only |
| D | Allocation bomb through a huge framebuffer size | Cap dimensions and total pixels before allocating | Cap is a guess (open decision) |
| E | Viewer gets control of the machine | No input path exists in slice 1; the receiver never creates an input device | Revisit with its own threat model |
| E | VNC path bypasses the consent gate | Every inbound connection goes through the same `SessionLoop` gate code; a test asserts no RFB bytes beyond the version string are sent and no frame is shown before Allow+code; **no timeout accepts** | New code path: needs review by the code owner |

`docs/crypto.md` needs a new section ("VNC: what it cannot give") when slice 3
lands, stating the loss of offline-resistance and pinning, so nobody believes the
VNC path has the properties of the OpenPlay path.

## 7. Slice plan

Each slice is one PR (`/op-plan` first, `/op-build` in a worktree), with the
tier of test that proves it (`docs/testing.md`: 1 unit, 2 in-process
loopback, 3 real desktop, 4 two machines).

- **Slice 0: spike (DONE for the build, stream, encodings and deny questions; the
  real-server try is still open, see "Slice 0 result").** Build `vnc-rs` on 1.88; does it
  accept a custom stream; which encodings; try it against one real server
  (x11vnc or TigerVNC). Output: update this note with facts, replacing every
  UNKNOWN above. Tier 3.
- **Slice 1 (BUILT, in-process tests only): `openplay-vnc` crate, RFB client core,
  view-only, Raw + CopyRect + DesktopSize, no TLS.** The API became
  `Viewer::connect(stream, Options)` and `Viewer::next_update()`, with a `Frame`
  (`width`, `height`, `rgba`, `sequence`) that slice 2 copies into the receiver's
  `FrameSlot`, rather than a `Stream` of events. Handshake (3.3/3.7/3.8), security None and VNC Auth, ServerInit,
  SetPixelFormat to RGBA, FramebufferUpdate decode, limits. API:
  `connect(stream, Options) -> impl Stream<Item = Event>` with `Frame` events.
  Tests, tier 1+2: a scripted in-process RFB *server* (a test helper in the
  crate) over `tokio::io::duplex`; Raw, CopyRect including overlapping copies,
  DesktopSize resize, rect out of bounds, oversized framebuffer, truncated
  stream, hostile name length, zlib bomb (later), `Debug` hygiene. Cross-platform
  and MSRV jobs cover it automatically.
- **Slice 2a (BUILT, scripted server only): Remote View window in the PC app,
  view only.** `openplay view [host:port] [--allow-no-password]` and a "Remote
  view" tab (`crates/apps/openplay-app/src/remote_view.rs`, decisions in
  `remote_view_model.rs`). Banner "Viewing <host> (view only)" with Disconnect on
  every page; Connect is always a click; a VNC password only when "Use a VNC
  password" is ticked (field masked, taken out of the form on Connect); a server
  with no authentication refused unless "Allow a computer with no password"
  (`Viewer::password_used`, checked before any picture is shown); pictures
  published at most every 66 ms, shrunk by whole factors to at most 4096 px a side.
  **No keyboard, mouse or clipboard is sent and none is planned in this slice:**
  control needs the Shared Input ability and the Allow plus code gate. Never
  tried against a real VNC server (none was installed) or on a touch screen.
- **Slice 2b: receiver "View a VNC screen" (A), still to do.** A `net/vnc.rs` plus a Share/Receive
  entry in the PC app that takes host:port and a password, makes a `Tile` and
  writes `FrameSlot`s. Tile label "VNC", "unencrypted" notice. Tier 2 (tile
  receives a frame from the scripted server), tier 3 (real server on one
  machine), tier 4 later. Status text avoids the banned words.
- **Slice 3: Zlib and ZRLE (or Tight via `vnc-rs`).** Tier 1 with recorded
  byte fixtures made by the scripted server; bomb and bounds tests.
- **Slice 4: TLS (VeNCrypt) client for A**, and the listen mode (reverse
  connection) behind the gate. Tier 2 with `rustls` loopback like
  `crates/net/openplay-signaling/tests/loopback.rs`.
- **Slice 5: the gate for inbound (B).** Pre-RFB refusal, held handshake,
  PendingConsent "VNC client at <ip>", code as the password, exclusive prompt,
  `Busy`, cool-down, one guess per Allow. Tests are the heart of this slice and
  mirror the existing gate tests in `net/tests.rs`: no frames before code; wrong
  code spends the Allow; second client gets `Busy`; ending one session does not
  clear another's prompt; no timeout path accepts; name is the IP, not client
  data. Add the `docs/crypto.md` section. Needs code owner approval.
- **Slice 6 (only if wanted): VNC server for viewers**, with desktop capture of
  the receiver. Separate design.
- Input: not scheduled.

## 8. Blast radius

- New crate `crates/protocols/openplay-vnc`; root `Cargo.toml` (members and
  workspace dependencies); `crates/apps/openplay-receiver/src/net/` (new
  `vnc.rs`, small hook in `gate.rs` for slice 5) and a label in `window/video.rs`;
  `crates/apps/openplay-app` for the entry page.
- Not touched: `openplay-protocol` (`PROTOCOL_VERSION` stays 2),
  `openplay-crypto` pairing (reused, not edited), `third_party/`,
  `openplay-airplay` fairplay code.
- CI: cross-platform and MSRV jobs include the new crate automatically (it has no
  GStreamer dependency, by design).
- Test tiers: 1 and 2 in CI for slices 1-5; tier 3 and 4 by hand and not yet
  done. Nothing in this note is "working" until a tier 4 log exists.

## 9. Open decisions for the owner

1. **Which B?** (a) listening for a reverse connection from a VNC server, (b)
   a VNC *server* in the receiver that shows the receiver's screen to phone
   viewers (a different feature, needs desktop capture of the receiver), or (c)
   drop B and rely on the OpenPlay sender and browser sender for phones. This
   note recommends (c) now, (a) later. "Phone VNC viewer shows its screen on
   the receiver" is not possible in RFB.
2. ~~Use `vnc-rs` or write our own~~ Decided by the spike: `vnc-rs`. Still for the
   owner: accept a dependency on a single-maintainer crate?
3. Discover VNC servers on the LAN (`_rfb._tcp` mDNS) or manual address only?
   Recommendation: manual address first.
4. Allow plain VNC Auth at all (opt-in, off by default), or VeNCrypt only?
   Recommendation: opt-in, labelled, and not on Wi-Fi guest networks.
5. How to mint `ConnectionId` for non-signaling sources: make a public
   constructor in `openplay-signaling` (touches the ownership-rules type), or a
   separate id type in `Tile`.
6. Move the name sanitiser into `openplay-common` so the receiver and VNC share
   one copy.
7. ~~Add a `deny.toml` and a `cargo-deny` CI step.~~ Both exist now; the licence
   claims for `vnc-rs` were machine-checked.
8. Does a remote cursor and clipboard ever show, and does Remote View
   (`docs/features-map.md:281`) with control ride this crate or the planned
   `openplay-abilities` path? This note assumes the latter and no input here.
9. Defaults for caps (framebuffer 8192x8192, rects per update, update rate) and
   the default listen port and whether listen mode is exposed in the UI at all.
10. Should a VNC tile be allowed to use "second screen" and drawing overlays?
