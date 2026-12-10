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
    W --> R[openplay-receiver]
    R --> P{Allow?}
```

The diagram shows where data goes, not the order of set-up. Each protocol
negotiates before media flows, and for OpenPlay the consent decision comes first:
the receiver builds no pipeline until the user presses Allow.

## Crate responsibilities

| Crate | Responsibility |
|---|---|
| `openplay-sender` | Sender GUI, receiver list, orchestration of the three casting paths |
| `openplay-receiver` | Receiver GUI, consent prompt, signalling session loop |
| `openplay-airplay` | AirPlay negotiation, HAP pairing, NTP, mirror stream |
| `openplay-miracast` | Wi-Fi Display RTSP negotiation, Wi-Fi Direct |
| `openplay-signaling` | TLS WebSocket client and server |
| `openplay-protocol` | OpenPlay message format and state machines |
| `openplay-pipeline` | GStreamer pipelines, encoder and decoder selection, WebRTC negotiation |
| `openplay-capture` | Screen capture |
| `openplay-discovery` | mDNS advertising and browsing |
| `openplay-crypto` | Certificate and TLS configuration |
| `openplay-common` | Configuration, paths, logging |

## Main decisions and trade-offs

| Decision | Reason | Cost |
|---|---|---|
| GStreamer for capture, encoding and WebRTC | Reuses platform encoders and `webrtcbin` | Runtime plugin dependencies; a missing `nice` plugin fails obscurely |
| One pipeline type per protocol | The transports differ | Fixes in one pipeline do not reach the others (format conversion exists only in the WebRTC sender) |
| Encoders probed at run time | Hardware varies | Registration and instantiation do not guarantee that configuration will succeed |
| Self-signed certificate pinned from mDNS | No certificate authority or host name on a LAN | Protects against eavesdropping only; not authentication |
| Consent prompt instead of pairing | A gate that is simple to get right | Every cast needs a person at the receiver; the sender's name is unverified |
| No STUN or TURN | No third party learns of a cast | Both machines must reach each other directly |
| No FairPlay | It would mean copying Apple's key tables | Receivers that require it cannot be used |
