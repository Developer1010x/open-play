# android/core-net/src/main/kotlin/org/openplay/core/net

The receiver's identity, signaling server and session loop.

- `ArmedKey.kt`: The same arming wait for any other question, and the wait again after the page was away.
- `QuestionSlot.kt`: Which question (the Allow prompt or the code) is on screen, and whether its buttons can be pressed already.
- `ReceiverAdvertiser.kt`: The interface for advertising the receiver over mDNS; the implementation needs an Android API and is in the app.
- `ReceiverIdentity.kt`: The receiver's self-signed certificate and key, saved and loaded (`ReceiverIdentity`), the `Fingerprint` helper, and the builder of the certificate's DER.
- `ReceiverSession.kt`: The session loop: joins the `SignalingServer` to the `Gate` on one thread, with the person's taps posted to the same thread.
- `ReceiverTxt.kt`: The mDNS TXT record a receiver advertises, built as the Rust receiver builds it.
- `SignalingServer.kt`: The TLS WebSocket signaling server with its limits (`SignalingLimits`), its events, connection handles, and `feed` for a connection it did not accept itself.
- `StreamBridge.kt`: `bridge`: a loopback socket in front of a connection that is only a pair of streams, so Android's TLS can run over it.
- `WebSocket.kt`: The parts of the WebSocket protocol a signaling server needs: the opening handshake and frames in both directions.

For status and usage see [android/core-net/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
