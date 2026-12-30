# android/core-reach/src/test/kotlin/org/openplay/core/reach

Tests of Reach.

- `FakeRelay.kt`: A scripted relay on loopback for the unit tests of the client.
- `ReachBackoffFixturesTest.kt`: Replays `fixtures/reach/backoff.json`: the receiver's waits between two IDs.
- `ReachClientTest.kt`: The client against the scripted relay, one rule at a time.
- `ReachFixturesTest.kt`: Replays the ID, message and address files in `fixtures/reach`.
- `ReachReceiverTest.kt`: The receiving switch against the scripted relay.
- `ReachSettingsTest.kt`: What is accepted and refused as a relay and a STUN server.
- `ReachWordingTest.kt`: The wording and limits, read against the Rust sources.
- `RustRelayInteropTest.kt`: The app's Reach code against the Rust relay and the Rust Reach client on loopback, in both directions; skipped unless the binaries are given.

For status and usage see [android/core-reach/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
