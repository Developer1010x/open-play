# android/core-captions/src/main/kotlin/org/openplay/core/captions

The caption rules and the controller for live captions of one received cast.

- `AudioQueue.kt`: A fixed-capacity queue of audio samples that drops the oldest on overflow, and the silence check `isSilent`.
- `Availability.kt`: Whether captions may be offered on this phone (`captionsUnavailable`), and `RecognizerRequest`, what the recogniser is asked for.
- `CaptionText.kt`: `sanitiseCaption`: cleans recogniser output and wraps it into the lines to show, within `CaptionLimits`.
- `Committer.kt`: Decides which words of a new result are new, by comparing with the end of what was already shown.
- `Downmix.kt`: Turns the received audio track into mono samples at the rate the recogniser is fed, and `toPcm16Le`.
- `LiveCaptions.kt`: The controller for one cast (`LiveCaptions`), with the `CaptionsDisplay` and `SpeechBackend` interfaces the app implements.
- `Notice.kt`: The fixed texts for why captions are not on (`Notice`), and `Phase`: off, starting or on.

For status and usage see [android/core-captions/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
