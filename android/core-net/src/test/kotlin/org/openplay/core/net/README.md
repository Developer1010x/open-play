# android/core-net/src/test/kotlin/org/openplay/core/net

Tests of the receiver's network side.

- `ArmedKeyTest.kt`: A question is disarmed when new and again when the page comes back.
- `QuestionSlotTest.kt`: The cases of the Rust `question.rs` tests, for the prompt and the code.
- `ReceiverIdentityTest.kt`: Fingerprints against the shared vectors, and the generated, saved and loaded identity.
- `ReceiverSessionTest.kt`: `ReceiverSession` over the real server and a hand-written TLS client, with a stand-in pairing engine.
- `ReceiverTxtFixturesTest.kt`: Replays `fixtures/discovery/txt_record.json`.
- `RustClientInteropTest.kt`: The Rust signaling client example against this server; skipped unless its path is given.
- `SignalingLimitsTest.kt`: Reads the default limits out of the Rust sources and compares them with `SignalingLimits`.
- `SignalingServerFeedTest.kt`: `SignalingServer.feed`: a fed connection gets the same TLS and limits and an address of its own.
- `SignalingServerHardeningTest.kt`: Regression tests for the findings of the security audit of this module, with the `TrickleRelay` helper.
- `SignalingServerTest.kt`: The server against a hand-written TLS WebSocket client, one test per limit.
- `TestClient.kt`: A minimal WebSocket client over TLS that accepts only the pinned certificate, with frames written by hand.

For status and usage see [android/core-net/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
