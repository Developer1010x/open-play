# android/app

The Android app module. One source tree gives two flavours: `phone` (`org.openplay`) receives and shares, and `board` (`org.openplay.board`) only receives.

| Name | What it holds |
|---|---|
| `build.gradle.kts` | The module's build: the two flavours, the ABIs, the dependencies on the `core-*` modules (several for `phone` only), and the `verifyBoard*NoCapture` tasks, which fail a board build that holds a capture permission, a foreground service, or MediaProjection, camera, Share, Notice Sync or Reach page code. |
| `board-r8.pro` | R8 rules for the board build only: keep every class of ours and of libwebrtc except its screen capturer and camera capturers, with no obfuscation and no optimisation. |
| `src/` | The source sets: `main` for both flavours, then one per flavour, build type and kind of test. See [src/main](src/main/README.md), [src/phone](src/phone/README.md), [src/board](src/board/README.md), [src/phoneDebug](src/phoneDebug/README.md), [src/test](src/test/README.md), [src/testPhone](src/testPhone/README.md) and [src/androidTestPhone](src/androidTestPhone/README.md). |

Build, flavours and usage: [android/README.md](../README.md).
