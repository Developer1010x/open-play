# android/core-sender/src/main/kotlin/org/openplay/core/sender

The sender's signaling side: where a share goes, the connection, and the handshake.

- `AbilityClient.kt`: The phone's side of the `ability` exchange during a share: asking, and opening a data channel only after a grant.
- `ClientWebSocket.kt`: The client half of the WebSocket protocol; a copy of `core-reach`'s, used for the signaling connection.
- `PickUpShare.kt`: Pick Up while sharing: asking, the `link` channel, a typed link sent on a press, and the computer's link waiting for Open.
- `ReceiverTarget.kt`: Where a share goes: `Discovered` or `Manual`, with `HostPort`, the `Fingerprint` helper and the name cleaning in `Names`.
- `SenderHandshake.kt`: The wait for Allow and the proofs both ways, a port of the Rust sender's `handshake.rs`; with `SignalingLink`, `ShareControl`, `Admission` and `ShareRefused`.
- `SenderPairing.kt`: The sender's side of pairing as handles (`SenderPairing`), its implementation over `core-crypto`'s JNI, and the `RememberedReceivers` interface.
- `SenderTls.kt`: The sender's TLS trust: pinned to a fingerprint, or unpinned while recording the certificate seen.
- `ShareSender.kt`: `ShareSender`: connects, sends the session request and runs the handshake; with `ShareOffer`, `OpenResult`, `SenderName` and `InstallId`.
- `SignalingConnection.kt`: One TLS WebSocket signaling connection to a receiver: messages decoded and validated into a queue, and pings.

For status and usage see [android/core-sender/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
