# android/core-links/src/main/kotlin/org/openplay/core/links/files

Quick Send over one `files` data channel.

- `FileNames.kt`: `sanitizeFileName`: the check and cleaning of a received file name, with its errors.
- `FileSink.kt`: Where received files go: the `FileSink` interface and `DirectorySink`, the one for a plain folder.
- `FilesChannel.kt`: The channel drivers: `FilesSendChannel` and `FilesReceiveChannel`, and the `Outbox` helpers that feed them.
- `Frames.kt`: The frames on the `files` channel: control frames (JSON) and file data, read and written, with `FailCode` and `FileEntry`.
- `QuickSend.kt`: The one incoming transfer and its state machine: offers, limits, the decision, and the results of each step.
- `Receiver.kt`: The receiving end of one transfer: frames in, files into a `FileSink`, frames out.
- `Sender.kt`: The sending end of one transfer: `SendItem`, `SendPlan` and `Sender`, which hands out one frame at a time.

For status and usage see [android/core-links/src/main/kotlin/org/openplay/core/links/README.md](../README.md), and for the whole app [android/README.md](../../../../../../../../../README.md).
