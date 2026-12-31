# android/app/src/main

Code and resources that both flavours use: receiving a cast, "Receive from Apple devices", and the shared look. Nothing that captures goes here.

| Name | What it holds |
|---|---|
| `AndroidManifest.xml` | The manifest both flavours share: the network, Wi-Fi multicast and wake-lock permissions the receiver needs, the application entry with backup off and the app theme, and the activities of "Receive from Apple devices" and "About OpenPlay" (not exported). |
| `kotlin/` | The shared Kotlin code, package `org.openplay.app`: [receive](kotlin/org/openplay/app/receive/README.md), [airplay](kotlin/org/openplay/app/airplay/README.md), [about](kotlin/org/openplay/app/about/README.md) and [ui](kotlin/org/openplay/app/ui/README.md). |
| `res/` | Android resources: the app name and the "Receive from Apple devices" title, the dark theme and its colours, and the rules that keep every file out of backups and device transfer. |

Status and usage: [android/app](../../README.md), and the whole app in [android/README.md](../../../README.md).
