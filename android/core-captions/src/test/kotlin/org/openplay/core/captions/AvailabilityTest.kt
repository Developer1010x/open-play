package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

/**
 * When captions may be offered ([captionsUnavailable]), what the recogniser is asked for ([RecognizerRequest]),
 * and the wording of the notices.
 */
class AvailabilityTest {
    @Test
    fun `only API 33 or newer with on-device recognition and sound`() {
        fun why(sdk: Int, recogniser: Boolean = true, sound: Boolean = true, microphone: Boolean = false) =
            captionsUnavailable(sdk, recogniser, sound, microphone)
        assertNull(why(33))
        assertNull(why(36))
        // 31 and 32 have the on-device recogniser but cannot feed it the cast:
        // it would listen to the microphone. No fallback.
        assertEquals(Notice.NEEDS_NEWER_ANDROID, why(32))
        assertEquals(Notice.NEEDS_NEWER_ANDROID, why(26))
        // No on-device recogniser: never the network one, whatever EXTRA_PREFER_OFFLINE says.
        assertEquals(Notice.NO_ON_DEVICE_RECOGNITION, why(34, recogniser = false))
        assertEquals(Notice.NO_SOUND, why(34, sound = false))
        // With the permission a recogniser that ignores the fed audio could hear the room.
        assertEquals(Notice.MICROPHONE_ALLOWED, why(34, microphone = true))
    }

    @Test
    fun `the request is 16 kHz mono pcm16, offline preferred`() {
        assertEquals(33, MIN_SDK)
        assertEquals(16_000, RecognizerRequest.SAMPLE_RATE)
        assertEquals(1, RecognizerRequest.CHANNELS)
        assertEquals("ENCODING_PCM_16BIT", RecognizerRequest.ENCODING)
        assertEquals(true, RecognizerRequest.PREFER_OFFLINE)
    }

    @Test
    fun `notices avoid the words of a finished cast and hold nothing said`() {
        val texts = Notice.entries.map { it.text } + CaptionsView.HEADER_ON + CaptionsView.HEADER_STARTING
        for (text in texts) {
            for (w in listOf("ended", "failed", "stopped", "error")) {
                assertFalse(text.lowercase().contains(w), "$text: $w")
            }
        }
    }
}
