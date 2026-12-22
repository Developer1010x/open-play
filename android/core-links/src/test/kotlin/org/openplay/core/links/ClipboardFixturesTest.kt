package org.openplay.core.links

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory
import org.openplay.core.links.clipboard.Arrived
import org.openplay.core.links.clipboard.CLIPBOARD_CHANNEL_LABEL
import org.openplay.core.links.clipboard.CLIPBOARD_MAX_FRAME_BYTES
import org.openplay.core.links.clipboard.ClipboardItem
import org.openplay.core.links.clipboard.ClipboardLink
import org.openplay.core.links.clipboard.ClipboardMode
import org.openplay.core.links.clipboard.ECHO_MEMORY
import org.openplay.core.links.clipboard.MAX_CLIPBOARD_BYTES
import org.openplay.core.links.clipboard.RATE_MAX_ITEMS
import org.openplay.core.links.clipboard.RATE_WINDOW_MS
import org.openplay.core.links.clipboard.SendFrames
import org.openplay.core.links.clipboard.SourceHints

/** Replays `fixtures/links/clipboard.json` (written by openplay-abilities/tests/links_fixtures.rs). */
class ClipboardFixturesTest {
    private val file = LinkFixtures.load("clipboard.json")

    private fun mode(name: String) = when (name) {
        "off" -> ClipboardMode.OFF
        "auto" -> ClipboardMode.AUTO
        "on_demand" -> ClipboardMode.ON_DEMAND
        else -> error(name)
    }

    private fun grants(granted: Boolean) =
        if (granted) FakeGrants("dev" to LinkAbility.CLIPBOARD) else FakeGrants()

    private fun describe(frames: SendFrames): String = when (frames) {
        is SendFrames.Frames -> "frames " + frames.frames.joinToString(",") { hex(it) }
        is SendFrames.Refusal -> "refused " + frames.why.rustName
    }

    private fun expected(result: JsonObject): String =
        if ("refused" in result) {
            "refused " + result.str("refused")
        } else {
            "frames " + result.arr("frames").joinToString(",") { hex(blob(it)) }
        }

    private fun describe(arrived: Arrived): String = when (arrived) {
        Arrived.Nothing -> "nothing"
        Arrived.CloseChannel -> "close_channel"
        is Arrived.Text -> "text " + hex(arrived.text.toByteArray())
        is Arrived.Refused -> "refused " + arrived.why.rustName
    }

    private fun expectedArrived(result: kotlinx.serialization.json.JsonElement): String =
        if (result is JsonPrimitive) {
            result.content
        } else {
            val o = result.jsonObject
            if ("text" in o) "text " + hex(blob(o.getValue("text"))) else "refused " + o.str("refused")
        }

    @Test
    fun constants_and_label_match() {
        val c = file.obj("constants")
        assertEquals(CLIPBOARD_CHANNEL_LABEL, file.str("label"))
        assertEquals(MAX_CLIPBOARD_BYTES.toLong(), c.num("max_clipboard_bytes"))
        assertEquals(CLIPBOARD_MAX_FRAME_BYTES.toLong(), c.num("max_frame_bytes"))
        assertEquals(ECHO_MEMORY.toLong(), c.num("echo_memory"))
        assertEquals(RATE_MAX_ITEMS.toLong(), c.num("rate_max_items"))
        assertEquals(RATE_WINDOW_MS, c.num("rate_window_ms"))
    }

    @TestFactory
    fun send(): List<DynamicTest> = file.arr("send").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val h = case.obj("hints")
            val item = ClipboardItem(
                case.str("mime"),
                blob(case.getValue("bytes")),
                SourceHints(h.bool("kde_password_manager_secret"), h.bool("concealed"), h.bool("exclude_from_history")),
            )
            val link = ClipboardLink("dev", mode(case.str("mode")))
            val g = grants(case.bool("granted"))
            val out = if (case.bool("pressed")) link.sendNow(g, item, 0) else link.localCopy(g, item, 0)
            assertEquals(expected(case.obj("result")), describe(out))
        }
    }

    @TestFactory
    fun receive(): List<DynamicTest> = file.arr("receive").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val link = ClipboardLink("dev", mode(case.str("mode")))
            val g = grants(case.bool("granted"))
            val steps = case.arr("steps").objects()
            val quirk = case.str("name").endsWith(RUST_QUIRK)
            for ((n, step) in steps.withIndex()) {
                val got = describe(link.onFrame(g, blob(step.getValue("frame")), step.num("now_ms")))
                if (quirk && got == "close_channel") return@dynamicTest // refusing a quirk is allowed
                assertEquals(expectedArrived(step.getValue("result")), got, "step $n")
            }
        }
    }

    @Test
    fun echo() {
        val g = grants(true)
        val link = ClipboardLink("dev", ClipboardMode.AUTO)
        for (step in file.arr("echo").objects()) {
            if ("frame" in step) {
                assertEquals(expectedArrived(step.getValue("result")), describe(link.onFrame(g, blob(step.getValue("frame")), 0)))
            } else {
                val out = link.localCopy(g, ClipboardItem.text(step.str("copy")), step.num("now_ms"))
                assertEquals(expected(step.obj("result")), describe(out), step.str("copy"))
            }
        }
    }

    @TestFactory
    fun mime_hints(): List<DynamicTest> = file.arr("mime_hints").objects().map { case ->
        DynamicTest.dynamicTest(case.str("name")) {
            val entries = case.arr("entries").objects().map { it.str("mime") to blob(it.getValue("data")) }
            val h = SourceHints.fromMimeEntries(entries)
            assertEquals(case.bool("kde_password_manager_secret"), h.kdePasswordManagerSecret)
            assertEquals(case.bool("concealed"), h.concealed)
            assertEquals(case.bool("exclude_from_history"), h.excludeFromHistory)
            assertEquals(case.bool("sensitive"), h.isSensitive)
        }
    }

    @Test
    fun every_case_was_replayed() {
        // A guard against an empty or truncated file passing silently.
        assertTrue(file.arr("send").size >= 25, "send")
        assertTrue(file.arr("receive").size >= 45, "receive")
        assertTrue(file.arr("receive").objects().any { it.str("name") == "rate_limited_then_window_passes" })
    }
}
