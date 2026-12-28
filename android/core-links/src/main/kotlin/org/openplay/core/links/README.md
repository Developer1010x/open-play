# android/core-links/src/main/kotlin/org/openplay/core/links

What Shared Clipboard, Quick Send and Pick Up share, and one folder for each of them.

- `DataChannel.kt`: The `DataChannel` interface the app implements, `SendResult`, `Flush`, `LinkAbility`, `LinkGrants`, `LinkClock` and the `Outbox` of frames waiting for a busy channel.
- `StrictJson.kt`: A strict JSON reader for the frames: it keeps repeated keys and number text, so the frame readers can refuse what serde refuses.
- `clipboard/`: Shared Clipboard: the decisions, the frames on the `clipboard` channel and the channel driver.
- `files/`: Quick Send: the frames on the `files` channel, both ends of a transfer, file names and where files are saved.
- `pickup/`: Pick Up: the link check and the prompt for the one link that waits for a person.

For status and usage see [android/core-links/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
