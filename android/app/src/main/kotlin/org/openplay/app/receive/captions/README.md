# android/app/src/main/kotlin/org/openplay/app/receive/captions

Live captions of a cast on the receiver (issue #194), made by Android's on-device speech recogniser. The rules are in `core-captions`; this is the part that needs Android.

| Name | What it holds |
|---|---|
| `AndroidSpeechBackend.kt` | `createOnDeviceSpeechRecognizer` fed the cast's sound through a pipe (`EXTRA_AUDIO_SOURCE`, Android 13), one listening session after another, never the microphone. |
| `FdPipe.kt` | The writing end of that pipe: `poll` before each write, so the writer never blocks. |
| `CaptionsControls.kt` | The switch, the reason it is greyed out, the band over the picture, and the tap of the cast's decoded sound. |

Never run on a device that has a recogniser. Status and usage: [android/README.md](../../../../../../../../../README.md), and [Live captions](../../../../../../../../../../docs/android-development.md#live-captions) on the developer page.
