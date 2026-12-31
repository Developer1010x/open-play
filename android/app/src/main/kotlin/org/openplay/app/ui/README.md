# android/app/src/main/kotlin/org/openplay/app/ui

The app's one look, used by every page of both flavours. Platform widgets only, no library.

| Name | What it holds |
|---|---|
| `LinkEntry.kt` | The box a link is typed or pasted into, with "Send link" (Pick Up): checked as it is typed, sent only on the press, kept in no saved state. |
| `RecentsPicture.kt` | The one owner of whether Android may keep a picture of a page for the recents list: captions and Pick Up each hold it off for their own reason. |
| `Kit.kt` | `Palette` (the desktop app's colours), the text and button styles, `Kit` (labels, buttons, cards, rows, fields, switches and the scrolling page), and `Node` with `Kit.show`, which describe a page and change only the views that differ. |

Status and usage: [android/app/src/main](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
