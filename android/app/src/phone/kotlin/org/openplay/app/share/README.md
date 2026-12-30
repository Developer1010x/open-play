# android/app/src/phone/kotlin/org/openplay/app/share

"Share screen" and "Share phone sound": the phone as a sender to a computer running the OpenPlay receiver, and the abilities (touch control, Camera Link, Notice Sync) the phone can ask that computer for during a share. Phone build only.

| Name | What it holds |
|---|---|
| `ShareActivity.kt` | The Share screen page: pick a receiver found on the network or type an address, the sound and "Stop after" options, Android's screen-capture dialog, the field for the receiver's code, Stop, and while sharing Pick Up with the computer's waiting link. |
| `ShareService.kt` | The share while it runs: a `mediaProjection` foreground service with a notification that names the receiver and has Stop. It runs the handshake (Allow, then the code, then the receiver's proof), then capture and the offer, and reconnects a lost session only through a new Allow. |
| `ShareState.kt` | What the share is doing, for the page and the notification, and the person's side of the handshake: the typed code and Stop. |
| `ShareMedia.kt` | `ShareMedia`: the screen (and sound, when asked) as libwebrtc tracks for one share. `SenderPeer`: the peer connection that offers them, with trickle ICE and the data channels. |
| `ShareEncoderFactory.kt` | The video encoder factory: H.264 only, libwebrtc's hardware factory first, else the platform's encoder through `MediaCodecH264Encoder`. |
| `MediaCodecH264Encoder.kt` | A libwebrtc video encoder over the platform's own `MediaCodec` H.264 encoder, fed YUV in byte buffers. |
| `PlaybackAudio.kt` | "Share phone sound": fills libwebrtc's audio buffers from a playback capture on the share's projection. It captures what other apps play, not the microphone. |
| `NsdBrowser.kt` | Browses `_openplay._tcp` with `NsdManager` and lists only receivers that have a port, an address and a valid fingerprint. |
| `ShareAbilities.kt` | Touch control, Camera Link, Notice Sync and Pick Up during one share: asks the computer, and opens an ability's data channel only after the computer granted it. Also `AbilitiesState`, what the pages show of the four. |
| `ShareDataChannel.kt` | core-links' `DataChannel` over one libwebrtc data channel of the share's peer connection. |
| `ControlActivity.kt` | The "Control the computer" page: a touchpad and a keyboard field, sent through the `input` channel once the computer allowed it. |
| `TypedKeys.kt` | The keys to press for one typed character, as Linux evdev key codes on a US keyboard. |
| `TestTone.kt` | A tone played as media, which the debug build can start to check "Share phone sound" on a device with no music app. |

Status and usage: [android/app/src/phone/kotlin/org/openplay/app](../README.md), and the whole app in [android/README.md](../../../../../../../../README.md).
