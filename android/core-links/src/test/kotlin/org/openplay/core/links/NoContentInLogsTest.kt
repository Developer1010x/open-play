package org.openplay.core.links

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/**
 * Clipboard text, file names and file bytes must never reach a log
 * (`the_transfer_code_never_logs_or_prints` in quick_send_transfer.rs). This
 * module has no logger at all; the check keeps it that way.
 */
class NoContentInLogsTest {
    @Test
    fun the_link_code_never_logs_or_prints() {
        val forbidden = listOf("println", "print(", "System.out", "System.err", "Log.", "Logger", "printStackTrace", "logging")
        val main = File("src/main/kotlin")
        val files = main.walkTopDown().filter { it.extension == "kt" }.toList()
        assertTrue(files.size >= 10, "found ${files.size} files under $main")
        for (file in files) {
            val text = file.readText()
            for (word in forbidden) assertFalse(text.contains(word), "${file.name} contains `$word`")
        }
    }
}
