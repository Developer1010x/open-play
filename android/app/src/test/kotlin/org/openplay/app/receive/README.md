# android/app/src/test/kotlin/org/openplay/app/receive

Unit tests of the receiver code in `src/main`, on a desktop JVM.

| Name | What it holds |
|---|---|
| `CastSessionsTest.kt` | The cast lifecycle with a fake engine and fake media: media only for a sender let in, every way out frees it, and what a failed or interrupted media path does. |
| `CastStatusTest.kt` | The status line of each cast phase, and the Second Screen size picked for a screen. |
| `RequestAlertTest.kt` | What the notice of a waiting request says on the other pages, and that it offers no Allow. |
| `ForgetWordingTest.kt` | The question asked before remembered devices are forgotten. |
| `captions/` | Tests of the Android side of live captions: see [captions](captions/README.md). |
| `links/` | Tests of Quick Send, Shared Clipboard and Pick Up: see [links](links/README.md). |

Status and usage: [android/app/src/test](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
