# android/app/src/main/kotlin/org/openplay/app/airplay

"Receive from Apple devices", in both flavours: the page that runs OpenPlay's Rust AirPlay receiver while it is open. The AirPlay, pairing and FairPlay code is in Rust, reached through `core-airplay`; none of it is written here.

| Name | What it holds |
|---|---|
| `AirPlayActivity.kt` | The page: the video underneath, with the waiting text, the Allow prompt and the code as a panel over it, and a line of pacing numbers that a tap hides or shows. |
| `AirPlayReceiver.kt` | Starts and stops the Rust receiver for the page, shows what Rust reports (waiting, the Allow prompt, the code, a cast) and passes the person's answer back. It keeps the receiver's identity and the devices the person ticked "Remember" in app-private files. |
| `AirPlayDecoder.kt` | Decodes the mirrored screen with the device's hardware H.264 decoder straight onto a surface, and shows each frame at the time the Rust receiver gives for it. |

Status and usage: [android/app/src/main](../../../../../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
