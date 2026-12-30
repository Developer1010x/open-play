# android/app/src/androidTestPhone

Instrumented tests of the `phone` flavour: they run on a device or an emulator, with the platform's own test runner and no test library.

| Name | What it holds |
|---|---|
| `AndroidManifest.xml` | Adds, for the phone's instrumented-test APK only, the `android.test.runner` library the tests are written against. |
| `kotlin/` | The tests: see [kotlin/org/openplay/app/webcam](kotlin/org/openplay/app/webcam/README.md) and [kotlin/org/openplay/app/reach](kotlin/org/openplay/app/reach/README.md). |

Status and usage: [android/app](../../README.md), and the whole app in [android/README.md](../../../README.md).
