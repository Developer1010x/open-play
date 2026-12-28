# android/core-protocol/src/test/kotlin/org/openplay/core/protocol

Tests of the wire format and the gate.

- `BitrateControllerTest.kt`: Replays `fixtures/bitrate/trace.csv`.
- `CodecEdgeTest.kt`: Codec inputs that the shared vectors do not hold.
- `CryptoFixturesTest.kt`: A disabled placeholder for the crypto vectors, which can only be replayed through the JNI library.
- `FakePairingEngine.kt`: A stand-in `PairingEngine` that keeps the handle rules and does no cryptography, with in-memory stores and a recording transport.
- `Fixtures.kt`: Reads the shared vectors from the repository's `fixtures/` folder, with JSON shortcuts.
- `GateTest.kt`: The rules of the gate, against the fake pairing engine.
- `ProtocolFixturesTest.kt`: Replays every case in `fixtures/protocol`, one test per case.
- `ReachGateFixturesTest.kt`: Replays `fixtures/reach/gate.json`: the gate's rules for a sender that came through a Reach relay.
- `SdpCodecsTest.kt`: Which SDP answers pass the codec rule, and how an offer's H.264 profile is read.

For status and usage see [android/core-protocol/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
