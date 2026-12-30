package org.openplay.app.receive.captions

import android.speech.SpeechRecognizer
import java.io.File
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.captions.RecognizerRestarts

/**
 * What can be checked of the Android side of captions without a device: the
 * error numbers core-captions copies from the SDK, and that the code which sees
 * the words neither logs nor keeps them and only makes the on-device recogniser.
 */
class CaptionsAdapterTest {
    private val sources = File("src/main/kotlin/org/openplay/app/receive/captions")
        .listFiles { f -> f.extension == "kt" }!!.toList()

    @Test
    fun `the error numbers are the SDK's`() {
        assertEquals(SpeechRecognizer.ERROR_NETWORK_TIMEOUT, RecognizerRestarts.ERROR_NETWORK_TIMEOUT)
        assertEquals(SpeechRecognizer.ERROR_NETWORK, RecognizerRestarts.ERROR_NETWORK)
        assertEquals(SpeechRecognizer.ERROR_SERVER, RecognizerRestarts.ERROR_SERVER)
        assertEquals(SpeechRecognizer.ERROR_SPEECH_TIMEOUT, RecognizerRestarts.ERROR_SPEECH_TIMEOUT)
        assertEquals(SpeechRecognizer.ERROR_NO_MATCH, RecognizerRestarts.ERROR_NO_MATCH)
        assertEquals(SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS, RecognizerRestarts.ERROR_INSUFFICIENT_PERMISSIONS)
        assertEquals(SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED, RecognizerRestarts.ERROR_LANGUAGE_NOT_SUPPORTED)
        assertEquals(SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE, RecognizerRestarts.ERROR_LANGUAGE_UNAVAILABLE)
    }

    @Test
    fun `nothing said is logged, stored, saved or sent, and only the on-device recogniser is made`() {
        assertTrue(sources.size >= 3, "found ${sources.size} files")
        val forbidden = listOf(
            "println", "print(", "Log.", "printStackTrace", "SharedPreferences", "onSaveInstanceState", "Bundle()",
            "java.io.File", "FileOutputStream", "openFileOutput", "java.net", "Clipboard", "requestPermissions",
        )
        for (file in sources) {
            val text = file.readText()
            for (word in forbidden) assertFalse(text.contains(word), "${file.name} contains `$word`")
            assertFalse(text.contains("createSpeechRecognizer("), "${file.name} may make a recogniser that uses a server")
        }
        assertTrue(sources.any { it.readText().contains("createOnDeviceSpeechRecognizer(") })
    }
}
