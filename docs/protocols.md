# Protocols

Three casting paths. All three are connected to the binaries and none is
finished, so the "State" column describes evidence, not confidence.

AirPlay and Miracast screen casts send **video only** (AirPlay also has
audio-only "Sound Only", below). OpenPlay can also send computer sound
(Opus), if the user turns it on. See
[architecture.md](architecture.md#the-three-casting-paths).

| Protocol | Discovery | Session setup | Transport | State |
|---|---|---|---|---|
| OpenPlay | mDNS `_openplay._tcp`, or by IP | TLS WebSocket signalling + Allow + code | WebRTC | Wired at both ends; tried by hand between two machines, no run recorded with the logs of both ends |
| Miracast | mDNS + Wi-Fi Direct | RTSP M1–M7, then a control channel held open | RTP/MPEG2-TS over UDP | Wired end to end; never verified against a real sink |
| AirPlay | mDNS `_airplay._tcp` | HTTP/plist, then HAP if asked | Mirror stream (TCP) | Video only without authentication; pairing reported working on a Mac (#27), video after pairing not built: tested receivers (Mac, UxPlay) need FairPlay for it (#66); no FairPlay |

---

## Miracast / Wi-Fi Display

The most fully specified path, and the least evidenced: nothing in this
repository has ever been confirmed to drive a real Miracast sink. Treat a cast
that fails as an OpenPlay bug until proven otherwise — that is not politeness,
it is the base rate. A defect that ended every cast within milliseconds of a
successful M1–M7 lived here undetected, because passing the handshake looks like
success in a log and nobody was watching a screen.

### Discovery

`MiracastBrowser` browses three service types, because sinks disagree about
which to advertise:

- `_display._tcp.local.` — the Wi-Fi Alliance MICE spec
- `_miracast._tcp.local.`
- `_wfd._tcp.local.`

On Linux, Wi-Fi Direct peers are found separately through `wifi_direct.rs`,
which talks to wpa_supplicant over D-Bus rather than NetworkManager.

### Two transports

**MICE (Miracast over Infrastructure).** Both machines are already on the same
network. The user supplies or discovers the sink IP, and `MiracastSession::start`
connects to it over TCP for RTSP negotiation. Not gated to any platform.

**Wi-Fi Direct P2P.** Linux only. `MiracastSession::start_wifi_direct` drives
wpa_supplicant to form a P2P group with GO intent 0 — preferring the client
role, as miraclecast does — then resolves the peer IP, by ARP if the
`GroupStarted` signal did not carry one.

Note the role inversion here, which surprises people: after the group forms, the
**source is the RTSP server**. OpenPlay listens on port 7236 for the sink to
connect to it, with a fallback to connecting outbound after 30 seconds if the
sink never does.

### RTSP negotiation (M1–M7)

`rtsp_server.rs` drives the WFD handshake as a fixed request/response sequence in
`negotiate()`. The `WfdState` enum labels the steps for log output; it is never
stored or transitioned:

| Step | Direction | Message |
|---|---|---|
| M1 | Source → Sink | `OPTIONS` |
| M2 | Sink → Source | `OPTIONS` request — the source replies `200 OK` with `Public:` |
| M3 | Source → Sink | `GET_PARAMETER` — capability query |
| M4 | Source → Sink | `SET_PARAMETER` — chosen parameters |
| M5 | Source → Sink | `SET_PARAMETER` with body `wfd_trigger_method: SETUP` |
| M6 | Sink → Source | `SETUP` with transport |
| M7 | Sink → Source | `PLAY` |

Video format negotiation lives in `wfd_params.rs` (`WfdVideoFormats`). On
success the session emits `SessionEvent::Ready` with the agreed resolution,
framerate and RTP port, and `MiracastSenderPipeline` starts streaming
H.264 in MPEG2-TS over RTP/UDP. Only the sink address and RTP port are used: the
pipeline has no scaler, so it encodes at the capture size whatever was agreed.

### After M7: the control channel is the session

Media goes out over UDP, which tells the sink nothing about whether the source
is still there. The session therefore lives on the RTSP connection, and
`serve_control_channel` holds it open for the whole cast: it answers what the
sink asks, pings on a keepalive timer when the sink has been silent, and returns
only when the sink ends the session or the connection breaks.

This is the part to be careful with when editing `run_session`, because the
failure is silent and looks like the sink's fault. **Returning early by any
route ends the cast**, not only by sending `Ended`: dropping `conn` shows the
sink a FIN on a session it was promised a timeout on, and dropping `evt_tx`
closes the channel, which the casting loop's select reads as `None` and treats
exactly like an `Ended`. An earlier version of this code sent `Ended` on the
line after `Ready` and every cast died in milliseconds.

---

## AirPlay

Sender only. Discovery, the session layer, TLV8, NTP, the mirror stream and HAP
transient pairing are implemented. Video reaches a receiver only if it accepts
`POST /stream` without authentication. FairPlay is written but **not wired into
the session flow at all** — see [crypto.md](crypto.md).

### Flow

1. `AirPlayBrowser` discovers receivers via mDNS `_airplay._tcp.local.`
2. `start_airplay_cast` in `sender/src/casting/airplay.rs` is called with the address
3. `AirPlaySession::start` spawns `run_session`, which:
   - starts the **NTP server** on port 7010 (`ntp.rs`)
   - tries an unauthenticated `http_session::negotiate` — `GET /info`, then
     `POST /stream`. On success the connection becomes a `MirrorStream` with a
     2-second heartbeat, and the session reports `Ready`
   - if `POST /stream` answers **401, 403, 404, 470 or 501**, falls back to
     `negotiate_with_auth`: `GET /info`, refuse unless feature bit 48 (transient
     pairing) is set, HAP **transient** pair-setup (`hap_pairing.rs`), then
     `POST /stream` over the encrypted control channel (`control_channel.rs`).
     There is no pair-verify step
   - **the fallback currently always ends in an error**, even when everything
     above succeeds, because `MirrorStream` cannot write into the encrypted
     channel. No video is sent on this path. Issue #66 found no receiver that
     needs no FairPlay at this point. UxPlay 1.73.7 has no `/stream` and no
     transient pairing, and it derives its mirror key from a FairPlay-encrypted
     `ekey`. A Mac answers `/stream` 404 and `SETUP` 455. Details and log lines
     are in [crypto.md](crypto.md#mirroring-after-pairing-what-receivers-require-issue-66)
4. `AirPlaySenderPipeline` captures and encodes, emitting H.264 NAL units to an
   appsink
5. The casting loop copies the SPS/PPS out of the first frame and sends them once
   as codec data, then forwards each access unit unmodified via
   `AirPlaySession::send_video_frame`

Two things this flow does **not** do, both worth knowing:

- **There is no FairPlay phase.** `session.rs` never references `fairplay.rs`,
  and `fp_setup` has no callers. `AppleTV2,*` / `AppleTV3,*` model strings only
  produce a warning; what refuses a receiver is the missing feature bit.
- **Only transient pairing is attempted.** The PIN flow (`pair_setup`) exists and
  is exercised by the `pair_probe` example, but the session path only ever calls
  `pair_setup_transient`.

On feature parsing: `AirPlayFeatures::parse` returns `Option<Self>` so a
malformed `features` string stays distinguishable from an absent one, but the
`/info` path deliberately discards that distinction with `unwrap_or_default()`,
treating a malformed value as "advertises nothing" rather than failing the whole
`/info` parse.

`ntp.rs` implements the timing channel; `mirror_header.rs` the per-frame header;
`tlv8.rs` the TLV8 encoding HAP uses throughout. The mirror connection itself is established by `POST /stream` in `http_session.rs`; `mirror_stream.rs` then
frames video, codec data and heartbeats onto it.

### Pairing modes

- `pair_setup_transient(addr)` — no PIN. Used when the receiver is set to
  "Everyone on the Same Network". Sends flags `0x10`, the `X-Apple-HKP: 4` header, and the standard transient PIN `3939`. **This is the only mode the session path uses.**
- `pair_setup(addr, pin)` — first-time pairing with a 4-digit PIN. Reachable via
  the `pair_probe` example, not from the session flow.
- `pair_verify(...)` — for later connections using stored Ed25519 keys.
  Implemented, with no callers.

Ed25519 signing and ChaCha20-Poly1305 are used in pair-setup M5/M6 (PIN flow
only); X25519 ECDH is used in `pair_verify`.

Pairings are not saved between runs. `hap_pairing.rs` has a `PairedDevice` type
(what `pair_verify` takes), but nothing stores one.

### Audio ("Sound Only", RAOP)

Sender only, Linux only (the sound comes from `pulsesrc` on the default output's
monitor). **Not tested against real AirPlay hardware**: everything below is
checked against the sources listed and against an in-process fake receiver
(`openplay-airplay/src/raop/tests.rs`), nothing more.

This is classic AirPlay audio (RAOP, "AirTunes v2"), not AirPlay 2 buffered
audio. Code: `crates/protocols/openplay-airplay/src/raop/`; GStreamer side
`crates/media/openplay-pipeline/src/airplay_audio_pipeline.rs`; sender
`crates/apps/openplay-sender/src/casting/airplay_audio.rs`; the `_raop._tcp`
lookup `crates/net/openplay-discovery/src/raop_lookup.rs`.

Flow:

1. Ticking **Sound Only** with an AirPlay receiver selected calls
   `start_airplay_audio_cast`. It browses `_raop._tcp` for up to 3 s for the
   record named `<deviceid without colons>@<name>`. That record gives the
   audio port (on old Apple TVs it is not the AirPlay port) and the TXT keys
   `tp`, `pw`, `sf`, `et`, `ek`. With no record, it tries unencrypted on the
   AirPlay port.
2. `choose_encryption` (`raop/receiver_txt.rs`) refuses, with a reason, a
   receiver that wants a password (`pw`), device verification (`sf` bit 9),
   TCP only (`tp`), or only FairPlay / MFi-SAP (`et` without 0 or 1). It sends
   **unencrypted** whenever `et` has 0 (every Apple TV listed by the sources
   has `et=0,3,5`), and uses the RSA scheme when `et` has 1 and either lacks 0
   or `ek=1` asks for it.
3. RTSP on the audio port: `OPTIONS *`, `ANNOUNCE` (SDP: `AppleLossless`,
   `a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100`, plus `rsaaeskey`/`aesiv` and
   an `Apple-Challenge` header only when encrypting), `SETUP` with
   `Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=…;timing_port=…`,
   `RECORD` with `Range: npt=0-` and `RTP-Info: seq=…;rtptime=…`, and
   `SET_PARAMETER volume` only if a volume is given (the sender gives none, so
   the receiver keeps its own). `OPTIONS *` every 25 s as a keep-alive.
   `FLUSH` and `TEARDOWN` on stop. A 401, 403, 470 or 453 is turned into a
   sentence saying what the receiver wanted.
4. Audio: the pipeline gives S16LE 44.1 kHz stereo PCM; the session cuts it into
   352-frame packets and wraps each in an **uncompressed ALAC** frame (1412
   bytes), because `avenc_alac` ignores `frame-size` and always emits 4096-frame
   frames. RTP payload type 96, marker bit on the first packet. If encrypting,
   each payload is AES-128-CBC from the session IV over its whole 16-byte
   blocks, the tail left clear.
5. Control port: a sync packet (`0x90 0xd4`, then `0x80 0xd4` every 44100
   frames) giving "now playing = next timestamp − latency", the NTP time, and
   the next timestamp. Latency is 11025 frames or the receiver's
   `Audio-Latency`, whichever is larger.
6. Timing port: the receiver's 32-byte timing requests (type 82) are answered
   (type 83) from the same clock. These are **not** NTP packets, so `ntp.rs`
   (48-byte NTP for mirroring) is not used. Only packets from the receiver's
   address are answered.

Not done in this slice: retransmit requests (type 85) are read and ignored;
the `Apple-Response` is not checked; no password (RTSP Digest), no pairing or
`auth-setup` for audio, no FairPlay (and `fairplay.rs` must stay uncalled); no
volume control in the UI; no AirPlay 2 (buffered audio, PTP).

Sources: "Unofficial AirPlay Protocol Specification" sections 2.1, 5 and 5.5
(<https://nto.github.io/AirPlay.html>); OwnTone `src/outputs/raop.c` and
`rtp_common.c` (<https://github.com/owntone/owntone-server>); libraop
`src/raop_client.c`, `raop_client.h` (<https://github.com/philippe44/libraop>);
Apple's ALAC codec `ALACEncoder.cpp`, `ALACBitUtilities.h`
(<https://github.com/macosforge/alac>); RFC 8017 7.1.1 for OAEP. Where they
disagree (sync packet bytes 2–3: `00 04` in the spec's capture, `00 07` in both
senders; base64 padding on `aesiv`: OwnTone keeps it, the spec and libraop do
not; 0 % volume: OwnTone sends −30 dB, we send −144, "muted"), the comment at
that spot in the code says which we follow and why.

---

## OpenPlay (WebRTC)

The native protocol, and the only one where both ends are OpenPlay.

Both programs use it. Tests cover the messages, signalling over loopback TLS, the
approval code, and two `webrtcbin`s carrying video and sound in one process.
Casts between two machines were made by hand in December 2026; none is recorded with
the logs of both ends. See
[architecture.md](architecture.md#the-openplaywebrtc-path) for the call path.

The protocol version is **3**. A build with another version is refused with
`VersionMismatch`. Version 3 added the Ability messages and data channels (see
[Abilities and data channels](#abilities-and-data-channels)); the session
messages did not change, and that is deliberate. A `SessionRequest` from a
protocol-3 build is still readable by a protocol-2 build, and the other way
round, so each sees the other's number and answers `VersionMismatch`. The
sender then shows "Receiver runs a different OpenPlay version — update both
ends". A request the receiver could not parse would get no answer at all, and
the sender would wait for Allow for ever.

### Message flow

```
sender                                           receiver
  │  (browses _openplay._tcp, or address typed in)  │  (advertises, fp in TXT)
  │────── TLS handshake ───────────────────────────▶│  pinned to fp if discovered
  │────── SessionRequest { paired } ───────────────▶│
  │                                                 │  ⟵ human presses Allow
  │
  │   new device:
  │◀───── PairingChallenge ─────────────────────────│  code shown on screen
  │────── PairingResponse ─────────────────────────▶│  user typed the code
  │◀───── PairingConfirm ───────────────────────────│
  │
  │   remembered device (instead of the three above):
  │◀───── AuthChallenge ────────────────────────────│
  │────── AuthResponse ────────────────────────────▶│
  │◀───── AuthConfirm ──────────────────────────────│
  │
  │◀───── SessionAccept { negotiated, data_channels }│
  │────── SdpOffer ────────────────────────────────▶│  builds ReceiverPipeline
  │◀───── SdpAnswer ────────────────────────────────│
  │◀──── IceCandidate, IceComplete (both ways) ────▶│
  │═════════ H.264, optional Opus ═════════════════▶│
  │────── Ping ─────▶ every second ◀───── Pong ─────│
  │────── SessionEnd ──────────────────────────────▶│  (either side may send)
```

A **files-only session** ("Quick Send" without a cast) is the same exchange
with `SessionRequest { files_only: true }` and no codec named. The Allow prompt
then asks about files, the code or remembered proof is the same, and the
offer has a data section only: no H.264 and no Opus line. The receiver ends
such a session if its offer names any section other than `m=application`
(whatever the port: a bundled section is written with port 0), builds a
pipeline that links no picture or sound, answers every ability other than
`files` with `deny/unsupported`, and refuses the request before any prompt
when it came through a relay or when the SCTP elements are missing. The
session takes one of the receiver's `max_screens` places. The sender asks for
its one offer by hand after the pipeline plays, never reconnects, and sends
`SessionEnd` when the transfer is final. Tested in one process, and by hand
between two machines (`docs/evidence/quick-send-files-only/`).

Another program on the sender's computer can ask the PC app for such a session,
over a protocol of its own on 127.0.0.1: [local-send.md](local-send.md). A
person there answers first; for the receiver nothing is different.

### Rejections and ends

A `SessionReject` has one of these reasons: `VersionMismatch`,
`NoCompatibleCodecs` (no H.264; also the answer to a files-only request that cannot
be served), `Busy`, `Denied`, `WrongCode`, and `NotPaired` (the remembered secret did not match; the
sender forgets it and asks for a code next time).

`Busy` has several causes. For one of them, an address that was refused a moment
ago and has to wait, the receiver adds `wait_secs`: the seconds left, rounded up,
told to the waiting address about its own wait only. The sender shows the number
(at most `MAX_WAIT_SECS`, 120) and does nothing else with it. A receiver from
before the field sends none, and a sender from before it passes over it, so
`PROTOCOL_VERSION` did not change. The wait itself is as before, and a try
during it still gets no prompt.

A refusal by the person (`Denied`, `WrongCode`) is final and the sender does not
retry it. `Busy` or a dropped link may be retried while reconnecting.

`SessionEnd` with `NetworkLost` or `Timeout` makes the sender reconnect. With
`UserStopped` or `Error` it ends the cast.

### Wire format

`SignalingMessage` in `openplay-protocol/src/message.rs`, as JSON over a
WebSocket.

**Session negotiation**
- `SessionRequest { sender_id, display_name, protocol_version, capabilities, paired, files_only }`
  (`files_only` is left out when false; a request with it names no codec)
- `SessionAccept { receiver_id, negotiated, data_channels }`
- `SessionReject { reason, wait_secs }` (`wait_secs` is optional and left out
  when there is none: see [Rejections](#rejections-and-ends))

`capabilities` is `{ video_codecs, audio_codecs, max_resolution, max_framerate,
supports_cursor }`. `negotiated` is `{ video_codec, audio_codec, max_bitrate_kbps,
framerate, screen }`; `screen` is the receiver's size in pixels, left out by a
receiver that does not say it, such as the desktop one. On the wire every message
has a `type` in snake case (`session_request`), and so have the reasons
(`no_compatible_codecs`).

**Approval code** (new device)
- `PairingChallenge { receiver_pub_ecdh }`
- `PairingResponse { sender_pub_ecdh, pin_proof }`
- `PairingConfirm { confirm, receiver_cert_fingerprint }`

The `*_pub_ecdh` fields carry SPAKE2 messages.

**Remembered device**
- `AuthChallenge { nonce }` / `AuthResponse { nonce, proof }` / `AuthConfirm { proof }`

**WebRTC signalling**
- `SdpOffer { sdp }` / `SdpAnswer { sdp }`
- `IceCandidate { candidate, sdp_mid, sdp_mline_index }` / `IceComplete`

**Session control**
- `BitrateHint { target_kbps, reason }` — receiver → sender, see below
- `Ping { timestamp_ms }` / `Pong { timestamp_ms, receiver_timestamp_ms }`
- `SessionEnd { reason }`, where `reason` is `UserStopped`, `Error`, `Timeout` or
  `NetworkLost`

**Abilities** (protocol 3)
- `Ability { kind, action }`, where `action` is `request`, `grant`,
  `deny { reason }` or `stop`

### Abilities and data channels

Protocol 3 splits the messages into two families. The `type` field says which:
`"ability"` is the Ability family, every other value is the Session family
above. `SignalingMessage::family()` gives it.

```json
{ "type": "ability", "kind": "files", "action": "request" }
{ "type": "ability", "kind": "files", "action": "grant" }
{ "type": "ability", "kind": "files", "action": "deny", "reason": "busy" }
{ "type": "ability", "kind": "files", "action": "stop" }
```

- `kind` is the name of an ability: lowercase letters, digits and `_`, starting
  with a letter, at most 32 bytes. It is a string on the wire, not a fixed list,
  so that a request for an ability this build does not know still arrives and is
  answered `unsupported`. The names this build knows are `Ability` in
  `openplay-abilities`.
- `reason` is `denied` (a person said no), `busy` (another prompt is on screen)
  or `unsupported`. A reason this build does not know, or a `deny` with no
  reason, is read as `other`: it is still a "no".
- An `action` this build does not know is read and ignored, never answered.
- A message that fails the checks (a `kind` that is not valid, a missing `action`, a `reason` that is not a string) is dropped on arrival, and **no `deny` is sent**. A device that asks for an ability must therefore not wait for an answer forever: the first feature that uses abilities needs its own "no answer" rule.
- Only a `request` is answered. Either device may send `stop` at any time.
- `openplay` is not an ability name: it is the label of the base data channel.
- The name rule is part of protocol 3. A message that breaks it is dropped
  with no answer, like every malformed message, so the rule cannot be loosened
  without raising `PROTOCOL_VERSION`.

An ability message asks and answers. What the ability then sends (a file, a
link, clipboard text) does **not** travel over signaling. It travels over a
WebRTC **data channel** on the peer connection the cast already has
(`openplay-pipeline/src/data_channel.rs`):

- Both devices need the GStreamer SCTP elements (`sctpenc`, `sctpdec`, in
  `gst-plugins-bad`). A receiver without them that is offered a data section
  answers, reports `Connected`, and then gets **no media at all** (measured:
  the same test carries sound with them and zero bytes without). So the
  receiver says in `SessionAccept { data_channels }` whether it has them, and
  the sender adds the data section only if that is `true` and it has them too.
  Without it the cast runs as before and abilities are not available (a
  files-only session has nothing else to carry, so it ends with a reason). A
  receiver that is offered a data section it cannot carry ends the session with
  that reason.
- The sender opens one channel, labelled `openplay`, before it makes the offer.
  It carries nothing. It puts a data section (`m=application`) in the offer, so
  that later channels open in-band with no new offer.
- A channel for an ability is labelled with the ability's `kind`, and is opened
  only after that ability was granted, by the device that **asked** for it.
- Each device gives `accept_data_channels` a rule. A channel from the peer whose
  label the rule refuses is closed at once and never handed to the application.
- One label, one channel: while a channel is open on a connection, whoever
  opened it, a second one with the same label is refused. Refusals are logged
  loudly only a few times.
- Channels are ordered and reliable. One message is at most 16 KiB
  (`MAX_DATA_MESSAGE_BYTES`); a bigger one from the peer closes the channel.
  That check runs after `webrtcbin` has received the whole message, so it
  limits what reaches the application; the SCTP stack's own maximum message
  size, which OpenPlay does not set, limits what is held before that.
- Unread messages are kept up to 1 MiB per channel (`MAX_QUEUED_BYTES`), each
  counted as its length plus a small fixed amount, so that empty messages
  count too. A peer that sends faster than the application reads has its
  channel closed.
- `DataChannel::send` refuses with `DataChannelBusy` while more than 1 MiB
  waits to go out (`MAX_BUFFERED_BYTES`); the caller waits and sends again.
  `Ok` means accepted for sending, not received: an ability that must know has
  the peer confirm.
- Message contents and data channel labels chosen by the peer are never logged (a label only by its length). An ability `kind` is logged at `debug`; it has been checked first, so it is at most 32 characters of `a-z`, `0-9` and `_`.

**Status.** The messages and the channels exist and are tested in-process
(`tests/data_channel_loopback.rs`, `tests/protocol_test.rs`, the signaling
loopback). **Six abilities use them: `files` (Quick Send), `clipboard`
(Shared Clipboard), `link` (Pick Up), `input` (touch control),
`camera` (Camera Link) and `notices` (Notice Sync).** The desktop sender asks
for the first three; the Android app, while it shares its screen, asks for `link`
and for the other three (the messages of those three are in
[architecture.md](architecture.md#ability-data-channels-input-camera-notices)).
During a cast, or in a files-only session, the
sender asks for `files`; the receiver asks its user, answers `grant` or `deny`,
and only after a grant keeps a `files` channel that sender opens
(`crates/apps/openplay-receiver/src/net/files.rs`,
`crates/apps/openplay-sender/src/casting/openplay/files.rs`). The sender opens
one `files` channel per set of files and closes it when the receiver has
answered `done`. The frames on that channel are in
[quick-send-design.md](quick-send-design.md), section 4. Files have gone between a Mac
and a Linux laptop, and between two Linux machines, with equal checksums (30 and 31
December 2026). The recorded runs were files-only sessions
(`docs/evidence/quick-send-files-only/`).

Shared Clipboard works the same way with the kind `clipboard`: the receiver
asks "Share clipboards with this device?", and after a grant the sender opens
one `clipboard` channel that stays open and carries text both ways
(`crates/apps/openplay-receiver/src/net/clipboard.rs`,
`crates/apps/openplay-sender/src/casting/openplay/clipboard.rs`). One item is a
start frame (byte `0x01`, then JSON `{"t":"text","v":1,"bytes":N}`) followed by
data frames (byte `0x02`, then up to 16383 bytes) until `N` bytes have come; at
most 64 KiB, UTF-8 text only, with no control characters except tab, line feed
and carriage return. It is on demand only: text leaves a machine when its user
presses "Send clipboard". There is no automatic mode yet. Text that arrives
stays on the clipboard after the cast, so a receiver in room mode (a shared
board) answers `unsupported`. It has run only in tests, in one process.

Pick Up works the same way with the kind `link`: the receiver asks "Send web
links to and from this device?", and after a grant the sender opens one `link`
channel that stays open and carries links both ways
(`crates/apps/openplay-receiver/src/net/link.rs`,
`crates/apps/openplay-sender/src/casting/openplay/link.rs`,
`LinkPipe` in `crates/abilities/openplay-abilities/src/link.rs`). One message is
one link: its normalised text in UTF-8, at most 2048 characters (8192 bytes),
with nothing around it. There is no reply: neither end is told whether a link was
shown, refused, dropped or opened. The end that gets a link checks it again and
shows it with its host; it opens only when a person there presses Open. One link
waits at a time and another is dropped. Each direction is limited to 5 links in
10 seconds. Three refused links in a row, or 20 over the limit, close the
channel, with a `stop` on signaling. So do three links in a row that the person
dismissed; the receiver then answers `denied` for the rest of the cast. A host
name over 253 characters is refused. A receiver in room mode answers
`unsupported`, since a browser would be a way out of the locked window. It has
run only in tests, in one process. The Android app speaks the same channel in
both roles (receiving a cast; the phone also while sharing its screen), with a
stricter check: it refuses `xn--` hosts, for example. It has run only in unit
tests for sending, and on an emulator with the Rust sender example for receiving.

A device that takes its open `files`, `clipboard` or `link` question back (`stop` before
a person answered) three times in one cast is answered `denied` from then on.

**Password managers.** The mark a password manager puts on a secret copy is
**not seen by the apps**: egui's paste event carries text only. So both "Send
clipboard" buttons say that they send whatever is copied, passwords included.
The rule that refuses a marked copy exists and is tested
(`SourceHints`, `crates/abilities/openplay-abilities/src/clipboard.rs`), but
nothing fills it in. That would need a clipboard reader of our own per system,
in place of egui's paste: it must read the text and the list of types from the
same clipboard offer, hand the types to `SourceHints::from_mime_entries`, and
refuse to send if the types cannot be read. The types to look for are
`x-kde-passwordManagerHint` (Linux), `org.nspasteboard.ConcealedType` and
`org.nspasteboard.TransientType` (macOS) and
`ExcludeClipboardContentFromMonitorProcessing` (Windows). What GNOME passes on
to an app is UNKNOWN.

A request for any other ability is answered with `unsupported`, and every other
channel is closed.

The sender lists `opus` in `audio_codecs` only when sound is shared, and the
receiver then answers `audio_codec: "opus"`.

**`BitrateHint`.** Only the receiver sends it, and only for a session it has
admitted whose media is connected. Every 2 seconds it reads the video
`inbound-rtp` stats of its `webrtcbin` (`packets-received`, `packets-lost`,
`jitter`, `bytes-received`) and feeds them to `BitrateController`
(`openplay-pipeline/src/bitrate.rs`). Two congested intervals in a row (loss
≥ 2 % or jitter ≥ 30 ms), or one with loss ≥ 10 %, step the target down: when
the link is full (loss ≥ 10 % or jitter) and the sender was sending at least
70 % of the target, to 90 % of what really got through; for loss alone, or a
sender well below its target (a still desktop), to 85 %, unless the sample
right before was such a step too. Rates are over the real time between
samples; one more than 4 s after the last only starts a new baseline. Three clean intervals (loss under 2 %, which NACK
repairs) step it up: by 25 % back towards the rate before a loss-only step,
by 15 % beyond. The target never leaves `[500 kbps, negotiated
max_bitrate_kbps]`, two intervals are ignored after a step down, and changes
under 5 % are not sent. `reason` is `packet_loss`,
`recovery`, or `high_rtt` for jitter (the receiver measures no round trip of
its own; jitter is its delay signal). The sender handles the hint only inside
its session loop, which starts after `SessionAccept`; one that arrives earlier
is dropped. It clamps `target_kbps` to `[MIN_BITRATE_KBPS, the bitrate it
started with]` and sets the encoder's `bitrate` property while playing.

The video of an OpenPlay cast offers NACK and resending (RTX) and the
receiver answers with them, asks for a keyframe when a loss cannot be
repaired (at most one each 300 ms, or each second to a sender that offered no
NACK; one that comes sooner is held and sent when the time is up), and waits up to 200 ms for a resent packet. A sender whose receiver
answered NACK sends a regular keyframe every 3 s, else every second. Peers
from before this negotiate none of it, so no `PROTOCOL_VERSION` change.

`SessionRequest.files_only` did not change `PROTOCOL_VERSION` either. A
receiver from before it ignores the field, finds no H.264 in the request and
answers `NoCompatibleCodecs` before it asks anyone (the `no_codecs` case in
`fixtures/protocol/inputs.json` pins that), so nobody is shown a prompt about
a screen for a request that was about files. The Android app reads the field
and does not serve such a session: its gate answers `NoCompatibleCodecs` before
any prompt, whatever codecs the request names (`Gate.kt`).

The `Pong` carries a real clock reading from the receiver. The sender uses only
its own echoed timestamp to show the round trip.

### State machines

`openplay-protocol/src/state.rs` has two machines which reject wrong
transitions.

```
Sender:   Idle → Discovering → Connecting → Pairing ─┐
                                          → Authenticating → Signaling → Streaming → Disconnecting
Receiver: Idle → Advertising → PendingConnection → Pairing ─┐
                                                  → Authenticating → Signaling → Receiving → Disconnecting
```

**Neither machine is wired up.** The two session loops keep their own order.

### Transport security

The signalling channel is TLS from the first byte. The certificate is
self-signed and the address is a bare LAN IP, so there is no CA or host name to
check. A discovered receiver is pinned to the `fp` TXT value. A receiver added by
IP is accepted as is, and the approval code, tied to that certificate, proves
who it is. The mDNS record is not authenticated, so the pin alone is not
authentication. See [crypto.md](crypto.md#the-approval-code).

### What is still missing

- **Renegotiation.** A second `SdpOffer` is logged and ignored.
- **Applying negotiated bitrate and frame rate.** The sender starts at its own
  values. A `BitrateHint` can only lower it from there, and the receiver keeps
  its hints at or below the `max_bitrate_kbps` it offered, but the sender never
  reads that value itself.
- **An automated run between two machines.** All tests run in one process.
