# android/app/src/phone/kotlin/org/openplay/app/reach

Reach (EXPERIMENTAL), receiving through a relay. Phone build only: the board does not offer it, and `verifyBoard*NoCapture` fails a board build holding this package.

| Name | What it holds |
|---|---|
| `ReachActivity.kt` | The notice, the relay address, an optional STUN server and the switch, off at every app start. The one-shot ID then shows on the receiver's waiting page. |

Status and usage: [android/app/src/phone](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
