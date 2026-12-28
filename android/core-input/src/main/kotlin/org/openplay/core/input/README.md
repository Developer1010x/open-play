# android/core-input/src/main/kotlin/org/openplay/core/input

Touch control's sending half: gestures, the sender switch, the limits and the `input` channel.

- `InputChannel.kt`: The transport: an `InputSink` over the `input` data channel, with heartbeats and a bounded wait queue.
- `InputLimits.kt`: The limits the receiving computer enforces (`InputLimits`), the `Reject` reasons and `checkButton`.
- `InputWire.kt`: The messages on the `input` data channel, written and read byte for byte as the Rust code does, and `InputReader`.
- `SenderInput.kt`: `SenderInput`, the switch of the sending half (idle, armed, capturing, released), with `AuthenticatedGranted` and `OutboundInput`.
- `TouchControl.kt`: `TouchControl`: joins the trackpad and `SenderInput` and adds the phone's rules for Stop, revoke, a lost link and its own budget; with the `InputSink` interface.
- `Trackpad.kt`: `TouchTrackpad`: turns touches into relative pointer motion, clicks, drags and scrolls; with `ContentRect` and `Touch`.

For status and usage see [android/core-input/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
