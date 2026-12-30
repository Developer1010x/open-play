package org.openplay.core.reach

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/** The wording is the desktop's, read out of the Rust sources. */
class ReachWordingTest {
    private val repo = File(System.getProperty("openplay.fixtures")).parentFile

    private fun rust(path: String, name: String): String {
        val source = File(repo, "crates/apps/$path").readText()
        val literal = Regex("""const $name: &str =\s*"((?:[^"\\]|\\.)*)";""", RegexOption.DOT_MATCHES_ALL)
            .find(source)?.groupValues?.get(1) ?: error("no const $name in $path")
        // A backslash at the end of a line eats the line break and the indent after it.
        return literal.replace(Regex("""\\\r?\n\s*"""), "")
    }

    @Test
    fun `the texts are the desktop's`() {
        val window = "openplay-receiver/src/window/reach.rs"
        assertEquals(rust(window, "LABEL"), ReachWording.RECEIVER_SWITCH)
        assertEquals(rust(window, "NOTICE"), ReachWording.RECEIVER_NOTICE)
        assertEquals(rust("openplay-receiver/src/net/reach.rs", "NO_DIRECT"), ReachWording.RECEIVER_NO_DIRECT)
        val dialog = "openplay-sender/src/app/reach_dialog.rs"
        assertEquals(rust(dialog, "NOTICE"), ReachWording.SENDER_NOTICE)
        assertEquals(rust(dialog, "MISTYPED"), ReachWording.MISTYPED)
        val sender = "openplay-sender/src/casting/openplay/reach.rs"
        assertEquals(rust(sender, "NO_DIRECT"), ReachWording.SENDER_NO_DIRECT)
        assertEquals(rust(sender, "ID_IS_USED"), ReachWording.ID_IS_USED)
    }

    @Test
    fun `what a relayed sender's questions say is the desktop's`() {
        val source = File(repo, "crates/apps/openplay-receiver/src/window/clipboard.rs").readText()
            .replace(Regex("""\\\r?\n\s*"""), "")
        assertTrue(source.contains("\"${ReachWording.CLIPBOARD_VIA_INTERNET}\""))
        assertTrue(ReachWording.CLIPBOARD_VIA_INTERNET.startsWith(ReachWording.VIA_INTERNET))
    }

    @Test
    fun `the status lines`() {
        val id = ReachId.random()
        assertEquals("New ID in 14:05", ReachWording.status(ReachView.Ready(id, 845_900), 0))
        assertEquals("New ID in 0:00", ReachWording.status(ReachView.Ready(id, 0), 5_000))
        assertEquals("Reach: why. New ID in 9 s", ReachWording.status(ReachView.Pause("why", 10_000), 1_000))
        assertEquals("", ReachWording.status(ReachView.Off, 0))
    }

    @Test
    fun `a typing mistake is told when the id is complete and not before`() {
        for (fine in listOf("", "0000", "0000-0000-00", "0000-0000-000", "oooo oooo ooo")) {
            assertFalse(ReachWording.mistyped(fine), fine)
        }
        for (wrong in listOf("0000-0000-001", "0000-0000-0000", "UUUU-UUUU-UUU")) {
            assertTrue(ReachWording.mistyped(wrong), wrong)
        }
    }
}
