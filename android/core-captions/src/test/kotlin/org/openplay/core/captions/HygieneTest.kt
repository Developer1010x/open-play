package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/** Nothing said may reach a log, a file, the clipboard or the network from this module. */
class HygieneTest {
    @Test
    fun `the captions code never logs, prints, writes files or opens sockets`() {
        val forbidden = listOf(
            "println", "print(", "System.out", "System.err", "Log.", "Logger", "printStackTrace", "logging",
            "java.io.File", "FileOutputStream", "Files.", "java.net", "Socket", "URL(", "HttpURLConnection",
            "Clipboard", "SharedPreferences",
        )
        val files = File("src/main/kotlin").walkTopDown().filter { it.extension == "kt" }.toList()
        assertTrue(files.size >= 6, "found ${files.size} files")
        for (file in files) {
            val text = file.readText()
            for (word in forbidden) assertFalse(text.contains(word), "${file.name} contains `$word`")
        }
    }
}
