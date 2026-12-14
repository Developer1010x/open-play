# openplay-protocol

Defines the wire format and state machines for the OpenPlay WebRTC signalling
protocol.

> **Status:** both programs and `openplay-signaling` use `SignalingMessage`,
> including the pairing and authentication messages. The two state machines have
> no callers, and `BitrateHint` is never sent or handled. The protocol version is
> 3. `SessionRequest` has a `paired` flag and `RejectReason` has `WrongCode`.
> Version 3 adds the Ability family (`AbilityMessage`): both programs read it and
> answer a request with `unsupported`, because no ability is wired to the network
> yet.

## What it contains

**`SignalingMessage`** — the single enum that covers every message exchanged over the WebSocket signalling channel. Tagged JSON with `"type": "snake_case_variant"`. Variants fall into five groups:

- Session negotiation: `SessionRequest`, `SessionAccept`, `SessionReject`
- Approval code, SPAKE2 (new device): `PairingChallenge`, `PairingResponse`, `PairingConfirm`
- Remembered device: `AuthChallenge`, `AuthResponse`, `AuthConfirm`
- WebRTC: `SdpOffer`, `SdpAnswer`, `IceCandidate`, `IceComplete`
- Control: `BitrateHint`, `Ping`, `Pong`, `SessionEnd`

**`SenderStateMachine` / `ReceiverStateMachine`** — enforce valid state transitions for each side. Invalid transitions return `StateError::InvalidTransition` containing the from-state, intended to-state, and triggering event.

**`sender_event_from_message()` / `receiver_event_from_message()`** — map incoming `SignalingMessage` values to the appropriate state event. Returns `None` for messages handled inline rather than through the state machine.

## State flows

Sender: `Idle → Discovering → Connecting → [Pairing →] Authenticating → Signaling → Streaming → Disconnecting → Idle`

Receiver: `Idle → Advertising → PendingConnection → [Pairing →] Authenticating → Signaling → Receiving → Disconnecting → Advertising`

## Tests

```bash
cargo test -p openplay-protocol
```
