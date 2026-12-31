# android/app/src/phone/kotlin/org/openplay/app

The phone build's entry point and its phone-only packages.

| Name | What it holds |
|---|---|
| `MainActivity.kt` | The phone's launcher activity: the receiver's pages, with buttons on the waiting page for "Receive from Apple devices", "Share screen", "Notice Sync" and Reach. |
| `reach/` | Receiving through a relay (Reach, EXPERIMENTAL), which the board does not offer: see [reach](reach/README.md). |
| `share/` | Sharing the phone's screen and sound to a computer, and the abilities asked for during a share: see [share](share/README.md). |
| `webcam/` | Camera Link, the phone as the computer's webcam: see [webcam](webcam/README.md). |
| `notices/` | Notice Sync, the phone's notifications shown on the computer: see [notices](notices/README.md). |

Status and usage: [android/app/src/phone](../../../../README.md), and the whole app in [android/README.md](../../../../../../../README.md).
