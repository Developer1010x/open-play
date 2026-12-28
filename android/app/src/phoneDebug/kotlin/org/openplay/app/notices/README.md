# android/app/src/phoneDebug/kotlin/org/openplay/app/notices

The debug hook of Notice Sync, in the phone debug build only.

| Name | What it holds |
|---|---|
| `NoticeDebugReceiver.kt` | A broadcast receiver for adb: attach or detach an in-memory transport, put one app on the allow list, post or take down three test notifications, and log counts. It logs no title, text, id or app name. |

Status and usage: [android/app/src/phoneDebug](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
