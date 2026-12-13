# openplay-airplay

AirPlay mirroring and audio (RAOP) protocol implementation. Handles the sender-side flow from
device discovery through stream setup to per-frame video delivery.

> **Interoperability status.** Video is only sent to a receiver that accepts
> `POST /stream` without authentication. For one that asks for authentication,
> transient pairing and the encrypted control channel are implemented but the
> session then returns an error, because the mirror stream cannot yet use that
> channel. Issue #66 found that every receiver tested needs FairPlay at that
> point. UxPlay 1.73.7 has no `/stream` and no transient pairing, and it keys the
> mirror stream from a FairPlay-encrypted `ekey`. A Mac answers `/stream` 404. So
> this was not built; see docs/crypto.md. Transient pairing was reported working
> against a Mac (issue #27; not independently reproduced, no log in the repo). Mirroring is not confirmed against any receiver.
> `fairplay.rs` uses an invented key derivation and **has no callers**. Read
> [docs/crypto.md](../../docs/crypto.md) before debugging a receiver that rejects
> a connection.

## Protocol phases

`AirPlaySession` drives these steps:

1. **Negotiation** (`http_session.rs`) — `GET /info`, then `POST /stream` with a binary plist. A missing mirroring feature bit only logs a warning.

2. **HAP pairing** (`hap_pairing.rs`), only if `POST /stream` answers 401, 403, 404, 470 or 501 — transient pair-setup (PIN `3939`), then `POST /stream` over the encrypted channel (`control_channel.rs`). PIN pairing, `pair_verify` and the SQLite pairing store exist, but the session does not use them.

3. **Mirror stream** (`mirror_stream.rs`), unauthenticated receivers only — TCP stream of 128-byte `MirrorHeader`s, each followed by its payload. The casting loop sends SPS/PPS codec data first, then video frames; the session adds a heartbeat every 2 seconds.

There is no FairPlay step. The mirroring session sends video only.

## Audio ("Sound only", `raop/`)

Classic AirPlay audio (RAOP) is a separate session, `raop::RaopSession`, used
by the sender's **Sound only** option on Linux. **Not tested against real
AirPlay hardware.**

1. **RTSP** (`raop/rtsp.rs`) on the receiver's `_raop._tcp` port: `OPTIONS`,
   `ANNOUNCE` with the SDP (`raop/sdp.rs`), `SETUP` (UDP server, control and
   timing ports), `RECORD`, optional `SET_PARAMETER` volume (`raop/volume.rs`,
   -30..0 dB, -144 muted), `OPTIONS` keep-alive, `FLUSH` + `TEARDOWN`.
2. **Audio** (`raop/rtp.rs`, `raop/alac.rs`): 352-frame packets of S16LE
   44.1 kHz stereo wrapped as uncompressed ALAC, RTP payload type 96; sync
   packets on the control port; answers to the receiver's timing requests.
3. **Encryption** (`raop/crypto.rs`): none when the receiver allows it (`et=0`);
   otherwise the `et=1` scheme, AES-128-CBC with the key RSA-OAEP-wrapped under
   Apple's published public key (SHA-256 of the modulus pinned in a test; see
   [docs/crypto.md](../../docs/crypto.md)). Receivers that want FairPlay,
   MFi-SAP, a password or pairing are refused with a reason
   (`raop/receiver_txt.rs`).

Not yet: retransmits, `Apple-Response` check, passwords, pairing for audio,
AirPlay 2. Sources for every wire detail are listed in `raop/mod.rs`.

## Key types

| Type | File | Purpose |
|---|---|---|
| `AirPlaySession` | session.rs | High-level orchestration; emits `SessionEvent::Ready` / `SessionEvent::Ended` |
| `AirPlayFeatures` | features.rs | Bitfield parsed from `0xHEX` or `0xLO,0xHI` mDNS TXT |
| `MirrorHeader` | mirror_header.rs | 128-byte fixed header: payload size (LE u32), packet type, NTP timestamp (BE u64) |
| `MirrorStream` | mirror_stream.rs | Writes codec data, video frames, and heartbeats over TCP |
| `NtpServer` | ntp.rs | Local NTP v4 server (stratum 1, reference "AIRP") required by some receivers |
| `Tlv8Item` | tlv8.rs | TLV8 encode/decode with automatic fragmentation for values > 255 bytes |
| `RaopSession` | raop/session.rs | AirPlay audio: RTSP handshake, ALAC over RTP, sync and timing; emits `SessionEvent::Ready` / `Ended` |

## Tests

```bash
cargo test -p openplay-airplay
```
