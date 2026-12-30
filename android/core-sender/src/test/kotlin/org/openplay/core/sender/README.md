# android/core-sender/src/test/kotlin/org/openplay/core/sender

Tests of the sender's signaling side.

- `AbilityClientTest.kt`: The phone asks; the computer grants, denies or stops; a channel opens only after a grant.
- `Fakes.kt`: Stand-ins for the tests: a fake pairing that keeps the handle rules, a fake link and control, and an in-memory store of receivers.
- `PickUpShareTest.kt`: Pick Up from a sharing phone against a scripted computer: asking, sending, refusals, hostile links and the dismissal limit.
- `ReachShareTest.kt`: A share through a relay: TLS over a pipe, nothing remembered, and no ICE server on any other cast.
- `RustReceiverInteropTest.kt`: The Kotlin sender against the Rust receiver probe; skipped unless the library and the probe are given.
- `SenderHandshakeTest.kt`: The states of the handshake, ported from the Rust tests, and more.
- `TargetAndTlsTest.kt`: Targets, name cleaning, fingerprints, the install id, and the TLS pin against `core-net`'s Kotlin signaling server.

For status and usage see [android/core-sender/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
