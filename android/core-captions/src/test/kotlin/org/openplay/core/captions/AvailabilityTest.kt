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
        assertNull(captionsUnavailable(33, onDeviceRecognitionAvailable = true, castHasSound = true))
        assertNull(captionsUnavailable(36, onDeviceRecognitionAvailable = true, castHasSound = true))
        // 31 and 32 have the on-device recogniser but cannot feed it the cast:
        // it would listen to the microphone. No fallback.
        assertEquals(Notice.NEEDS_NEWER_ANDROID, captionsUnavailable(32, true, true))
        assertEquals(Notice.NEEDS_NEWER_ANDROID, captionsUnavailable(26, true, true))
        // No on-device recogniser: never the network one, whatever EXTRA_PREFER_OFFLINE says.
        assertEquals(Notice.NO_ON_DEVICE_RECOGNITION, captionsUnavailable(34, false, true))
        assertEquals(Notice.NO_SOUND, captionsUnavailable(34, true, false))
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
        for (n in Notice.entries) {
            for (w in listOf("ended", "failed", "stopped", "error")) {
                assertFalse(n.text.lowercase().contains(w), "${n.name}: $w")
            }
        }
    }
}
