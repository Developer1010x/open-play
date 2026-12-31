# android/app/src/test/kotlin/org/openplay/app/receive/links

Unit tests of `receive/links` in `src/main`, on a desktop JVM.

| Name | What it holds |
|---|---|
| `AndroidLinksTest.kt` | Where the files question says files go, per Android version. |
| `LinksHubTest.kt` | `LinksHub` with fake channels and a fake device side: ability questions and grants, a file from offer to saved, clipboard text, links, Stop, and the session's end. |
| `ReceivedFilesTest.kt` | `ReceivedFiles`: which names are half files, the clean-up after a killed run, and exporting without writing over a file or following a link. |
| `StagingSinkTest.kt` | `StagingSink`: a file stays a private half file until installed, delete leaves nothing, and refused names and links are turned away. |

Status and usage: [android/app/src/test/kotlin/org/openplay/app/receive](../README.md), and the whole app in [android/README.md](../../../../../../../../../README.md).
