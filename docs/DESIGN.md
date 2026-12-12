# Design

A short overview. [architecture.md](architecture.md) has the detail.

## Flow

```mermaid
flowchart LR
    D[mDNS and Wi-Fi Direct discovery] --> L[Receiver list in openplay-sender]
    L --> C[Screen capture]
    C --> E[H.264 encoder]
    E -->|AirPlay| A[Mirror stream over TCP]
    E -->|Miracast| M[MPEG2-TS over RTP/UDP]
    E -->|OpenPlay| W[webrtcbin]
    S[Computer sound, optional] -->|Opus, OpenPlay only| W
    W --> R[openplay-receiver]
```

The diagram shows where data goes, not the order of set-up. Each protocol
negotiates before media flows. For OpenPlay, approval comes first:

```mermaid
flowchart LR
    Q[SessionRequest] --> A{Allow pressed?}
    A -->|No| X[Refused]
    A -->|Yes| K{Remembered device?}
    K -->|Yes| V[Proof of stored secret]
    K -->|No| C[6-digit code, SPAKE2]
    V --> OK[SessionAccept]
    C --> OK
```

The receiver builds no pipeline till both steps are done.

## Crate responsibilities

| Crate | Responsibility |
|---|---|
| `openplay-app` | PC app: sharing and receiving in one window |
| `openplay-sender` | Sender GUI, receiver list, orchestration of the three casting paths |
| `openplay-receiver` | Receiver GUI, consent prompt and code, signalling session loop |
| `openplay-airplay` | AirPlay negotiation, HAP pairing, NTP, mirror stream |
| `openplay-miracast` | Wi-Fi Display RTSP negotiation, Wi-Fi Direct |
| `openplay-signaling` | TLS WebSocket client and server |
| `openplay-protocol` | OpenPlay message format and state machines |
| `openplay-pipeline` | GStreamer pipelines, encoder and decoder selection, WebRTC negotiation |
| `openplay-capture` | Screen capture |
| `openplay-discovery` | mDNS advertising and browsing |
| `openplay-crypto` | Certificate, TLS configuration, approval code and remembered devices |
| `openplay-common` | Configuration, paths, logging |
| `openplay-ui` | Theme and widgets used by both windows |

## Main decisions and trade-offs

| Decision | Reason | Cost |
|---|---|---|
| GStreamer for capture, encoding and WebRTC | Reuses platform encoders and `webrtcbin` | Runtime plugin dependencies; a missing `nice` plugin fails obscurely |
| One pipeline type per protocol | The transports differ | Fixes and features in one pipeline do not reach the others (sound, crop and scaling are OpenPlay only) |
| Encoders probed at run time | Hardware varies | Registration and instantiation do not guarantee that configuration will succeed |
| Self-signed certificate, pinned from mDNS | No certificate authority or host name on a LAN | The pin alone is not authentication; the approval code is |
| Allow button for every cast | The person at the screen stays in control | Nobody can cast to an unattended receiver; a reconnect asks again |
| SPAKE2 code tied to the certificate | Code is never sent; one guess per Allow; a relay fails | Code has to be typed once per device |
| Code instead of fingerprint for IP-added receivers | No discovery, so nothing to pin | The first TLS connection accepts any certificate; nothing is shown till the code is proved |
| No STUN or TURN | No third party learns of a cast | Both machines must reach each other directly |
| No FairPlay | It would mean copying Apple's key tables | Receivers that require it cannot be used |
