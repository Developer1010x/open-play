# android/core-camera/src/main/kotlin/org/openplay/core/camera

Camera Link: parameters, frames, the wire messages and both ends of a session.

- `CameraChannel.kt`: The phone's transport: a `CameraShare` over the `camera` data channel, sending start, then frames one at a time.
- `CameraLink.kt`: The computer's end of a session (ask, decide, start, frames, stop) with its states, results and the `CameraSink` interface for the virtual camera. The phone does not run it; it is here so the phone's end can be checked against the same rules in one JVM.
- `CameraShare.kt`: The phone's end: the `CameraCapture` interface the app implements, and `CameraShare`, which opens the camera only after the computer's Allow.
- `CameraWire.kt`: The messages on the `camera` data channel (start, started, stop, frame, frame data), written and read byte for byte as the Rust code does, and `CameraReader`.
- `Frames.kt`: `Frame`, the bounded drop-oldest `FrameQueue` with its counters, and the `Watchdog` on frame size, rate and stalls.
- `StreamParams.kt`: The stream parameters a phone announces (`StreamParams`), their limits (`CameraLimits`) and the errors of the check.

For status and usage see [android/core-camera/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
