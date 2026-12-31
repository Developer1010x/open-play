# android/app/src/test/kotlin/org/openplay/app/receive/captions

Unit tests of the Android side of live captions, on a desktop JVM.

| Name | What it holds |
|---|---|
| `CaptionsAdapterTest.kt` | The recogniser error numbers are the SDK's, and the captions sources never log or keep what is said and only make the on-device recogniser. The adapter itself needs a device and is not run here. |

Status and usage: [android/app/src/test](../../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../../README.md).
