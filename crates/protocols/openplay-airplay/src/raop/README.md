# crates/protocols/openplay-airplay/src/raop

AirPlay audio: classic RAOP over RTSP, sender side. It sends this computer's sound to an AirPlay receiver.

| Name | What it holds |
|---|---|
| `mod.rs` | Module header, the list of sources the module was written from, the audio format constants and the re-exports. |
| `session.rs` | One RAOP audio session: handshake, streaming, teardown. |
| `rtsp.rs` | A small RTSP client for RAOP's control connection. |
| `sdp.rs` | The SDP body of RAOP's ANNOUNCE. |
| `rtp.rs` | RAOP's RTP packets: audio, sync, and timing replies. |
| `alac.rs` | Uncompressed ALAC frames, which wrap the PCM for RAOP. |
| `crypto.rs` | RAOP audio encryption, the scheme of the AirPort Express. |
| `receiver_txt.rs` | What a receiver's `_raop._tcp` TXT record says about sending it audio. |
| `volume.rs` | RAOP volume, sent with `SET_PARAMETER`. |
| `tests.rs` | An in-process fake RAOP receiver on localhost that the session is run against. |

Status and usage are in the crate README; this folder is described in [the `src` README](../README.md).
