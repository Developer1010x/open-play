# android/app/src/main/kotlin/org/openplay/app/receive/links

Quick Send, Shared Clipboard and Pick Up on the receiving side, for senders the gate already let in. Each ability needs a person's yes, for the cast only.

| Name | What it holds |
|---|---|
| `LinksHub.kt` | The hub: core-abilities' grants and its one prompt, the data channels kept only while their grant stands, and core-links' drivers for files, clipboard text and links. It runs on one thread of its own and logs no content. |
| `LinksView.kt` | What the screen shows of the three abilities: the ability question, the transfer and its stage, a link waiting for Open or Dismiss, the grants with their Stop buttons, and a note. |
| `AndroidLinks.kt` | The device side: the clipboard, opening a link, and where received files are put (Downloads through MediaStore where the platform allows it, else the app's own folder), with no storage permission. |
| `ReceivedFiles.kt` | Where Quick Send puts files: each transfer is received into a private folder of its own, then the verified files are handed to an exporter and the folder is deleted. Also the clean-up of what a killed run left. |
| `StagingSink.kt` | core-links' `DirectorySink` for one transfer's folder on Android: a file is a hidden, private `.part` file until it is verified, and is installed by a rename to a free name. |

Status and usage: [android/app/src/main/kotlin/org/openplay/app/receive](../README.md), and the whole app in [android/README.md](../../../../../../../../../README.md).
