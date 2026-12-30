# crates/protocols/openplay-airplay/src

The source of `openplay-airplay`, the AirPlay sender protocol. Read [`docs/crypto.md`](../../../../docs/crypto.md) before touching the pairing files.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list and `AirPlayError`. |
| `session.rs` | `AirPlaySession`: one mirroring session as a background task, with commands in and `SessionEvent`s out. |
| `http_session.rs` | The plain HTTP part of negotiation: `GET /info`, `POST /stream`, and reading replies. |
| `plist_guard.rs` | Bounds a receiver's property list (size, nesting, object count, shared references) before the `plist` crate parses it. |
| `features.rs` | `AirPlayFeatures`: the `features` bitmask of a receiver's TXT record. |
| `hap_pairing.rs` | HomeKit Accessory Protocol (HAP) pairing for AirPlay. |
| `srp.rs` | SRP-6a client math for HAP pair-setup. |
| `tlv8.rs` | TLV8 encoding and decoding for HAP pairing messages. |
| `control_channel.rs` | The encrypted AirPlay 2 control channel used after pair-setup. |
| `mirror_header.rs` | The header in front of every mirror packet. |
| `mirror_stream.rs` | `MirrorStream`: writes codec data, video frames and heartbeats to the TCP stream. |
| `ntp.rs` | A small NTP server that receivers query, and the NTP timestamp of the present moment. |
| `raop/` | AirPlay audio (RAOP), sender side: see [raop/README.md](raop/README.md). |
| `fairplay.rs` | not used: it has no callers. |

Status and usage: [the crate README](../README.md).
