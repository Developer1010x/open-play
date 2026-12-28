# android/app/src/phone/kotlin/org/openplay/app/notices

Notice Sync on the phone: reading notifications of the apps the person allowed and passing them to the computer of the current session. Phone build only.

| Name | What it holds |
|---|---|
| `NoticeListenerService.kt` | The notification listener service. It hands each notification to `NoticeRelay` and logs nothing. |
| `NotificationReader.kt` | `NotificationView`, one posted notification with its content behind calls, and `readNotification`, which checks the app from the package name before any content is read. |
| `NoticeRelay.kt` | Joins the listener, the person's allow list and the session's transport. While no transport is attached nothing is read or sent. Also `restoreAllowList`, which rebuilds a saved list under core-notices' rules. |
| `NoticeTransport.kt` | `NoticeTransport`, where Notice Sync's messages go for one session, and `InMemoryNoticeTransport`, which keeps what it was given. |
| `Notices.kt` | The process's one `NoticeRelay`, the allow list's storage in app-private preferences, and the check for notification access. |
| `NoticeSettingsActivity.kt` | The Notice Sync settings page: notification access, then one switch per app, all off until the person turns one on. Also `NoticeMenu`, which opens the page. |

Status and usage: [android/app/src/phone/kotlin/org/openplay/app](../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
