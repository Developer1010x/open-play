# android/app/src/main/kotlin/org/openplay/app/about

"About OpenPlay", the page both flavours open from the main screen.

| Name | What it holds |
|---|---|
| `AboutText.kt` | Every word on the page, with a switch for the phone or the board build. A claim here must match "Project status" in `CLAUDE.md`. |
| `AboutActivity.kt` | The page: one card for each section, in the app's look. It uses no network and asks for nothing. |

Status and usage: [android/app/src/main](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
