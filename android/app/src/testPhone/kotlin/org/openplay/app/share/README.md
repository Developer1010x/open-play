# android/app/src/testPhone/kotlin/org/openplay/app/share

Unit tests of the phone's Share code, on a desktop JVM.

| Name | What it holds |
|---|---|
| `CaptureSizeTest.kt` | `ShareMedia.captureSize`: the long side is capped and both sides are even. |
| `TypedKeysTest.kt` | `TypedKeys` (characters to US-keyboard key codes, every press released), and the camera size and camera list that `CameraEncoder` picks. |

Status and usage: [android/app/src/testPhone](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
