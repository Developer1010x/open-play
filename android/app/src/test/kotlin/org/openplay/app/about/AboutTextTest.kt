package org.openplay.app.about

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/** What "About OpenPlay" says, in both flavours. */
class AboutTextTest {
    private val phone = AboutText.sections(phone = true, version = "9.8.7", filesSavedIn = "Downloads/OpenPlay")
    private val board = AboutText.sections(phone = false, version = "9.8.7", filesSavedIn = "Downloads/OpenPlay")

    private fun text(page: List<AboutText.Section>) = page.joinToString("\n") { it.heading + "\n" + it.paragraphs.joinToString("\n") }

    @Test
    fun `every section is there, in order, with something in it`() {
        val headings = listOf(
            AboutText.WHAT, AboutText.HOW, AboutText.WAYS, AboutText.FEATURES,
            AboutText.RUNS_ON, AboutText.SAFETY, AboutText.VERSION,
        )
        for (page in listOf(phone, board)) {
            assertEquals(headings, page.map { it.heading })
            assertTrue(page.all { section -> section.paragraphs.isNotEmpty() && section.paragraphs.all { it.isNotBlank() } })
        }
    }

    @Test
    fun `no paragraph is long`() {
        val sentenceEnd = Regex("""[.!?]["]?(\s|$)""")
        for (paragraph in (phone + board).flatMap { it.paragraphs }) {
            assertTrue(paragraph.length <= MAX_CHARS, "${paragraph.length} characters: $paragraph")
            assertTrue(sentenceEnd.findAll(paragraph).count() <= 3, "more than three sentences: $paragraph")
        }
    }

    @Test
    fun `the board never says this app shares its screen`() {
        val page = text(board)
        for (claim in listOf(
            "Share screen", "this phone", "Control the computer", "Use as webcam", "Camera Link",
            "Notice Sync", "When you share", "touchpad",
        )) {
            assertFalse(page.contains(claim, ignoreCase = true), "the board page says \"$claim\"")
        }
        assertTrue(page.contains("only receives"))
    }

    @Test
    fun `features carry their exact names`() {
        val received = listOf("Second Screen", "Quick Send", "Shared Clipboard", "Pick Up", "Reach")
        for (name in received) {
            assertTrue(text(phone).contains(name), name)
            assertTrue(text(board).contains(name), name)
        }
        for (name in listOf("Camera Link", "Notice Sync")) assertTrue(text(phone).contains(name), name)
        // No other spelling or casing of a name, anywhere.
        for (name in received + listOf("Sound Only", "Camera Link", "Notice Sync")) {
            val anyCase = Regex("\\b${name.replace(" ", "[ -]?")}\\b", RegexOption.IGNORE_CASE)
            for (found in anyCase.findAll(text(phone) + text(board))) assertEquals(name, found.value)
        }
    }

    @Test
    fun `no other company's feature name is used for ours`() {
        val page = text(phone) + text(board)
        for (name in listOf("AirDrop", "AirPlay", "Handoff", "Sidecar", "Continuity", "Universal Clipboard")) {
            assertFalse(page.contains(name, ignoreCase = true), name)
        }
    }

    @Test
    fun `files are said to go where this device puts them`() {
        for (page in listOf(phone, board)) assertTrue(text(page).contains("Files go to Downloads/OpenPlay."))
    }

    @Test
    fun `the version and flavour are the build's`() {
        assertTrue(text(phone).contains("OpenPlay 9.8.7 (phone)."))
        assertTrue(text(board).contains("OpenPlay 9.8.7 (board)."))
    }

    @Test
    fun `the oldest Android named is the build's minSdk`() {
        // Gradle runs unit tests with the module's folder as the working directory.
        val minSdk = Regex("""minSdk\s*=\s*(\d+)""").find(File("build.gradle.kts").readText())!!.groupValues[1]
        // API 26 is Android 8.0: a new minSdk needs new words.
        assertEquals("26", minSdk)
        for (page in listOf(phone, board)) assertTrue(text(page).contains("Android 8.0 or newer"))
    }

    private companion object {
        const val MAX_CHARS = 240
    }
}
