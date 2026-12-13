# openplay-airplay

AirPlay mirroring protocol implementation. Handles the sender-side flow from
device discovery through stream setup to per-frame video delivery.

> **Interoperability status.** Video is only sent to a receiver that accepts
> `POST /stream` without authentication. For one that asks for authentication,
> transient pairing and the encrypted control channel are implemented but the
> session then returns an error, because the mirror stream cannot yet use that
> channel. Transient pairing was reported working against a Mac in issue #27 (not independently reproduced; no log in the repo). Video after pairing is issue #66.
> `fairplay.rs` uses an invented key derivation and **has no callers**. Read
> [docs/crypto.md](../../docs/crypto.md) before debugging a receiver that rejects
> a connection.

## Protocol phases

`AirPlaySession` drives these steps:

1. **Negotiation** (`http_session.rs`) — `GET /info`, then `POST /stream` with a binary plist. A missing mirroring feature bit only logs a warning.

2. **HAP pairing** (`hap_pairing.rs`), only if `POST /stream` answers 401, 403, 404, 470 or 501 — transient pair-setup (PIN `3939`), then `POST /stream` over the encrypted channel (`control_channel.rs`). PIN pairing, `pair_verify` and the SQLite pairing store exist, but the session does not use them.

3. **Mirror stream** (`mirror_stream.rs`), unauthenticated receivers only — TCP stream of 128-byte `MirrorHeader`s, each followed by its payload. The casting loop sends SPS/PPS codec data first, then video frames; the session adds a heartbeat every 2 seconds.

There is no FairPlay step. Video only; no sound is sent.

## Key types

| Type | File | Purpose |
|---|---|---|
| `AirPlaySession` | session.rs | High-level orchestration; emits `SessionEvent::Ready` / `SessionEvent::Ended` |
| `AirPlayFeatures` | features.rs | Bitfield parsed from `0xHEX` or `0xLO,0xHI` mDNS TXT |
| `MirrorHeader` | mirror_header.rs | 128-byte fixed header: payload size (LE u32), packet type, NTP timestamp (BE u64) |
| `MirrorStream` | mirror_stream.rs | Writes codec data, video frames, and heartbeats over TCP |
| `NtpServer` | ntp.rs | Local NTP v4 server (stratum 1, reference "AIRP") required by some receivers |
| `Tlv8Item` | tlv8.rs | TLV8 encode/decode with automatic fragmentation for values > 255 bytes |

## Tests

```bash
cargo test -p openplay-airplay
```
