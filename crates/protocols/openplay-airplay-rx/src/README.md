# crates/protocols/openplay-airplay-rx/src

The source of `openplay-airplay-rx`, OpenPlay's own AirPlay receiver, a Rust port of UxPlay. Read [`docs/crypto.md`](../../../../docs/crypto.md) first.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header and the module list. |
| `server.rs` | The receiver's sockets: the control port, and for each cast the mirror stream port, a timing port and two audio ports. |
| `conn.rs` | One AirPlay control connection: the request handlers, with the Allow gate in place of UxPlay's PIN. |
| `gate.rs` | Who may cast: OpenPlay's Allow screen, then a code, for Apple devices. The app implements `Admission`. |
| `rtsp.rs` | RTSP and HTTP requests and responses on the control connection. |
| `bplist.rs` | Binary plists from the network, with bounds. |
| `pairing/` | Pairing, server side: see [pairing/README.md](pairing/README.md). |
| `fairplay/` | FairPlay, receiver side: see [fairplay/README.md](fairplay/README.md). |
| `mirror.rs` | The screen-mirroring stream: packets with a header and a payload, decrypted into H.264 access units. |
| `playout.rs` | When to show each frame, so a mirrored screen moves evenly. |
| `txt.rs` | What the receiver says about itself: the `_airplay._tcp` and `_raop._tcp` TXT records, also sent in `GET /info`. |
| `advertise.rs` | mDNS registration of `_airplay._tcp` and `_raop._tcp` on the control port. |
| `test_client.rs` | A test AirPlay device for loopback tests in other crates, behind the `test-client` feature. |
| `conn_tests.rs` | Tests of the connection state machine against a test device and a fake Allow screen. |
| `server_tests.rs` | Tests of the whole receiver over loopback TCP with a test device. |

Status and usage: [the crate README](../README.md).
