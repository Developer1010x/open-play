# android/app/src/phone

What only the `phone` flavour has: its launcher activity, sharing the screen, and the abilities the phone can ask a computer for during a share.

| Name | What it holds |
|---|---|
| `AndroidManifest.xml` | Adds, for the phone build only: the foreground-service, media-projection, `RECORD_AUDIO` and notification permissions that Share screen and "Share phone sound" need; the `CAMERA` permission and an optional camera feature for Camera Link; a query for launcher apps, used by Notice Sync's settings; the launcher `MainActivity`; the Share, Control and Webcam activities; the `mediaProjection` foreground service `ShareService`; and Notice Sync's settings activity and notification listener service. |
| `kotlin/` | The phone's Kotlin code, package `org.openplay.app`: see [kotlin/org/openplay/app](kotlin/org/openplay/app/README.md). |
| `res/` | The strings of Share screen and of Notice Sync. |

Status and usage: [android/app](../../README.md), and the whole app in [android/README.md](../../../README.md).
