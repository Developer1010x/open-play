# android/app/src/phoneDebug

What only the debug build of the `phone` flavour has: a hook that lets a script over adb stand in for a connected computer when checking Notice Sync.

| Name | What it holds |
|---|---|
| `AndroidManifest.xml` | Adds, for the phone debug build only, the broadcast receiver `NoticeDebugReceiver` with its `org.openplay.debug.NOTICES_*` actions. It is exported and protected by the `DUMP` permission, which adb's shell holds and an ordinary app cannot get. |
| `kotlin/` | The receiver's code: see [kotlin/org/openplay/app/notices](kotlin/org/openplay/app/notices/README.md). |

Status and usage: [android/app](../../README.md), and the whole app in [android/README.md](../../../README.md).
