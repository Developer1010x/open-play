# android/core-notices/src/main/kotlin/org/openplay/core/notices

Notice Sync on the phone: what may be sent, and how it is sent.

- `AppAllowList.kt`: The apps whose notices may leave the phone (`AppAllowList`), and the error for an app that cannot be allowed.
- `Notice.kt`: The limits of Notice Sync, `RawNotice`, the cleaned `Notice`, `sanitize` and its errors.
- `NoticeChannel.kt`: The transport: what `NoticeSource` decides to send, as messages on the `notices` data channel, with a bounded wait queue.
- `NoticeSource.kt`: The decisions for one session: a posted notification goes through the grant, shape, allow-list and rate checks; with `NoticeIds`, which makes the id sent in place of a listener key.
- `NoticeWire.kt`: The post and withdraw messages on the `notices` channel, written and read byte for byte as the Rust code does, and `NoticeReader`.

For status and usage see [android/core-notices/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
