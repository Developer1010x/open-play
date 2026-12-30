package org.openplay.core.captions

/**
 * Whether captions can be offered for a cast on this phone. OpenPlay sends
 * nothing anywhere, so only Android's **on-device** recogniser is used (whether
 * the phone maker's recognition service itself makes network calls is not under
 * OpenPlay's control):
 *
 * - API 33 or newer, because only then can the recogniser be fed the cast's sound
 *   instead of the microphone (`RecognizerIntent.EXTRA_AUDIO_SOURCE` and its
 *   `_ENCODING`, `_SAMPLING_RATE`, `_CHANNEL_COUNT`, all since 33 in the SDK's
 *   api-versions.xml). Below 33 the recogniser listens to the microphone, which
 *   would caption the room and not the cast: refused, with no fallback.
 * - `SpeechRecognizer.isOnDeviceRecognitionAvailable(context)` (since 31) is true;
 *   the recogniser is made with `createOnDeviceSpeechRecognizer` (since 31), never
 *   `createSpeechRecognizer`, which may send audio to a server.
 *   `EXTRA_PREFER_OFFLINE` (since 23) is set as well, but it is only a preference
 *   and is never the guard.
 * - The cast has a sound track.
 * - The app does **not** hold `RECORD_AUDIO`. A recogniser that does not take the
 *   fed audio is free to open the microphone instead; without the permission
 *   Android refuses that for this app. The phone build holds it once "Share phone
 *   sound" was used; the board build never declares it.
 *
 * Returns `null` when captions may be offered, else why not.
 */
fun captionsUnavailable(
    sdkInt: Int,
    onDeviceRecognitionAvailable: Boolean,
    castHasSound: Boolean,
    microphoneAllowed: Boolean,
): Notice? = when {
    !castHasSound -> Notice.NO_SOUND
    sdkInt < MIN_SDK -> Notice.NEEDS_NEWER_ANDROID
    !onDeviceRecognitionAvailable -> Notice.NO_ON_DEVICE_RECOGNITION
    microphoneAllowed -> Notice.MICROPHONE_ALLOWED
    else -> null
}

/** Lowest API level with `EXTRA_AUDIO_SOURCE`. */
const val MIN_SDK = 33

/**
 * What the app's recogniser adapter must ask for. The names on the right are the
 * Android constants; this module has no Android classes, so it only records them.
 */
object RecognizerRequest {
    /** `EXTRA_AUDIO_SOURCE_SAMPLING_RATE`. */
    const val SAMPLE_RATE = Downmix.TARGET_RATE
    /** `EXTRA_AUDIO_SOURCE_CHANNEL_COUNT`. */
    const val CHANNELS = 1
    /** `EXTRA_AUDIO_SOURCE_ENCODING` = `AudioFormat.ENCODING_PCM_16BIT`, little-endian, see [toPcm16Le]. */
    const val ENCODING = "ENCODING_PCM_16BIT"
    /** `EXTRA_PREFER_OFFLINE` = true. */
    const val PREFER_OFFLINE = true
    /** `EXTRA_PARTIAL_RESULTS` = true, so words show while a sentence is said. */
    const val PARTIAL_RESULTS = true
}
