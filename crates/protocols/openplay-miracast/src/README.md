# crates/protocols/openplay-miracast/src

The source of `openplay-miracast`, the Miracast / Wi-Fi Display sender protocol.

| Name | What it holds |
|---|---|
| `lib.rs` | Crate header, the module list and `MiracastError`. |
| `session.rs` | `MiracastSession`: one session as a background task that reaches the sink, negotiates over RTSP and reports `SessionEvent`s. |
| `rtsp_server.rs` | The RTSP side of Wi-Fi Display: the M1 to M7 negotiation and the control channel that stays open during the cast. |
| `wfd_params.rs` | Wi-Fi Display parameters: video formats, audio codecs, RTP ports, and the choice of a resolution. |
| `wifi_direct.rs` | Linux: Wi-Fi Direct (P2P) discovery and group formation through wpa_supplicant over D-Bus. |

Status and usage: [the crate README](../README.md).
