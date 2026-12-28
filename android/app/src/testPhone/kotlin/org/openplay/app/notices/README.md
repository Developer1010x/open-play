# android/app/src/testPhone/kotlin/org/openplay/app/notices

Unit tests of the phone's Notice Sync code, on a desktop JVM.

| Name | What it holds |
|---|---|
| `NoticeRelayTest.kt` | The listener's side with a fake notification: an app not on the list is not read, nothing is read with no computer attached, dismissals, the rate limit, and restoring a saved list. |
| `NoticeRelayChannelTest.kt` | Notice Sync over the `notices` data channel, read back with the computer's own reader: public, private and secret notices, a busy channel, and a channel that closes. |

Status and usage: [android/app/src/testPhone](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
