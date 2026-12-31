# android/app/src/main/kotlin/org/openplay/app/receive

The OpenPlay receiver inside the app, used by both flavours: the receiver itself, its pages (waiting, the Allow prompt, the code, the cast) and the media of the senders on screen.

| Name | What it holds |
|---|---|
| `ReceiverController.kt` | The app's one receiver per process: the identity in app-private storage, the TLS signaling server, the gate with the JNI pairing engine and the remembered senders, the session loop, then mDNS. It hands media messages to `CastSessions` and ability messages to `links/LinksHub`. Allow and the code are the gate's. |
| `ReceiverScreen.kt` | The receiver's pages: waiting (name, address, short fingerprint, "Forget remembered devices"), the Allow prompt, the code, and the cast. The prompt says the name is the sender's choice, "Remember this device" starts unticked, and Allow and Deny work only a moment after the prompt appears. |
| `ReceiverActivityHelper.kt` | What each flavour's `MainActivity` calls to receive: start the receiver, show its pages, keep the screen on, turn Reach off when the pages are no longer shown, and stop the receiver when the activity finishes. |
| `RequestAlert.kt`, `RequestAlerts.kt` | A waiting request told on every other page of the app: a box with "Show request" and "Deny", never Allow. |
| `ForgetWording.kt` | The words of "Forget remembered devices" and of the question before it forgets. |
| `CastSessions.kt` | The media of every sender on screen, and when it is made and freed. Media is made only for a sender the gate let in; this class can end a session and cannot let anyone in. |
| `CastStatus.kt` | The phases of a cast (connecting, live, interrupted), the status line for each, how long an interrupted cast waits, and the Second Screen size to pick on the computer for a screen. |
| `NsdReceiverAdvertiser.kt` | mDNS advertisement over `NsdManager`: `_openplay._tcp` with the receiver's TXT record, holding a Wi-Fi multicast lock while registered. |
| `captions/` | Live captions of the cast on screen: see [captions](captions/README.md). |
| `links/` | Quick Send, Shared Clipboard and Pick Up for senders the gate let in: see [links](links/README.md). |

Status and usage: [android/app/src/main](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
