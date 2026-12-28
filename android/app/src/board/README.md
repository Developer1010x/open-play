# android/app/src/board

What only the `board` flavour has: its launcher activity. The board only receives.

| Name | What it holds |
|---|---|
| `AndroidManifest.xml` | Adds, for the board build only, the launcher `MainActivity`, which handles rotation and other configuration changes itself. It adds no permission and no service. |
| `kotlin/` | The board's Kotlin code: see [kotlin/org/openplay/app](kotlin/org/openplay/app/README.md). |

Status and usage: [android/app](../../README.md), and the whole app in [android/README.md](../../../README.md).
