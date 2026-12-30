# android/core-reach/src/main/kotlin/org/openplay/core/reach

Reach for both sides: the ID, the relay client, and the receiver's place at a relay.

- `ClientWebSocket.kt`: The client half of the WebSocket protocol over any pair of streams.
- `ReachClient.kt`: Talks to one relay: `park` as a receiver or `connect` with an ID as a sender; with `Parked` and `RelayPipe`.
- `ReachException.kt`: What can go wrong at the relay (`ReachError`, with the texts for the user) and the exception that carries it.
- `ReachId.kt`: The Reach ID: made, parsed with forgiving typing, shown, and hidden in `toString`.
- `ReachPlace.kt`: The receiver's side: holds one place at the relay, shows its ID and hands the sender that brings it to the signaling server; with the waits between IDs (`ReachTiming`, `ReachBackoff`) and `ReachView`.
- `ReachReceiver.kt`: The receiving side as the app uses it: turn on, turn off, what to show, and which sessions get the STUN server.
- `ReachSettings.kt`: What the user types: the relay and an optional `stun://host:port`, checked before anything is sent.
- `ReachWording.kt`: The words on screen, matched to the computer's, and the two time limits for a direct connection.
- `ReachTarget.kt`: A receiver on another network, for the sender: made only from an ID somebody typed, and connects once.
- `RelayAddress.kt`: The address of a relay as the user typed it, read as a strict subset of what the Rust code accepts.
- `RelayMessage.kt`: The relay's control messages before a pipe exists, the refusal reasons, and the sender's connect request.
- `StrictJson.kt`: This module's own copy of the strict JSON reader, used for the relay's messages.

For status and usage see [android/core-reach/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
