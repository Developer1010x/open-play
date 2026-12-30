# android/core-protocol/src/main/kotlin/org/openplay/core/protocol

The signaling messages, their codec and checks, and the receiver gate.

- `BitrateController.kt`: Works out the bit rate the sender should encode at from what the network did to the video; with `NetworkSample` and `BitrateTarget`.
- `Gate.kt`: The receiver gate: Allow, then the code or the proof of a remembered sender. A files-only request (`filesOnly`) is refused before any prompt. Also what the screen shows (`GateStatus`), `GateTransport`, `GateConfig` and the Reach prompt texts.
- `PairingEngine.kt`: The interfaces the gate calls for the code exchange and the remembered-device check (`PairingEngine`), and for the store of remembered senders (`RememberedSenders`).
- `SdpCodecs.kt`: The codec rule for the SDP answer an Android receiver sends, checked on the answer before it is applied or sent.
- `SignalingCodec.kt`: JSON text to and from `SignalingMessage`, matching the Rust side, and `ParseException`.
- `SignalingMessage.kt`: Every signaling message and the types inside them, and `PROTOCOL_VERSION`.
- `Validation.kt`: The limits and checks on a message (`validate`), on a name (`checkName`) and on an ability kind, with the Rust error texts.

For status and usage see [android/core-protocol/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
