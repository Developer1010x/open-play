# android/core-links/src/main/kotlin/org/openplay/core/links/clipboard

Shared Clipboard over one data channel.

- `ClipboardChannel.kt`: `ClipboardChannel`: a `ClipboardLink` over one `DataChannel`, with an `Outbox` and the limits on refused items; `ClipboardEnded` says why it ended.
- `ClipboardLink.kt`: One end of the `clipboard` channel with one device: the start and data frames of an item, read and written.
- `SharedClipboard.kt`: The decisions of Shared Clipboard: the mode, what text may leave or arrive, the refusal reasons, the echo memory and the rate limit.

For status and usage see [android/core-links/src/main/kotlin/org/openplay/core/links/README.md](../README.md), and for the whole app [android/README.md](../../../../../../../../../README.md).
