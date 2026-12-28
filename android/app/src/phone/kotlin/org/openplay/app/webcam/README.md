# android/app/src/phone/kotlin/org/openplay/app/webcam

Camera Link from the phone, during a share: the phone's camera as the computer's webcam. Phone build only.

| Name | What it holds |
|---|---|
| `WebcamActivity.kt` | The "Use as webcam" page: asks for the camera permission only on Start, waits for the computer to allow it, shows a red bar with Stop while the camera is open, and stops the webcam when the page is left. |
| `CameraEncoder.kt` | The capture: Camera2 into the platform's `MediaCodec` H.264 encoder through its input surface, giving one Annex B access unit per frame. The camera can be changed while it streams. |

Status and usage: [android/app/src/phone/kotlin/org/openplay/app](../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
