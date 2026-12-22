package org.openplay.core.captions

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.double
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/**
 * Replays fixtures/captions/text.json, commit.json and queue.json, written by
 * crates/media/openplay-captions/tests/fixtures.rs. A change to the Rust rules or
 * to this port makes one of these fail.
 */
class CaptionFixturesTest {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "captions").also { require(it.isDirectory) { "no fixtures at $it" } }
    }

    private fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject

    private fun floats(o: JsonObject, k: String) =
        o.getValue(k).jsonArray.map { it.jsonPrimitive.double.toFloat() }.toFloatArray()

    @Test
    fun `text matches Rust`() {
        val f = load("text.json")
        val d = f.getValue("defaults").jsonObject
        assertEquals(d.getValue("max_line_chars").jsonPrimitive.int, CaptionLimits().maxLineChars)
        assertEquals(d.getValue("max_lines").jsonPrimitive.int, CaptionLimits().maxLines)
        val cases = f.getValue("cases").jsonArray
        assertTrue(cases.size >= 20)
        for ((i, c) in cases.withIndex()) {
            val o = c.jsonObject
            val limits = CaptionLimits(o.getValue("max_line_chars").jsonPrimitive.int, o.getValue("max_lines").jsonPrimitive.int)
            val want = o.getValue("lines").takeIf { it != JsonNull }?.jsonArray?.map { it.jsonPrimitive.content }
            assertEquals(want, sanitiseCaption(o.getValue("raw").jsonPrimitive.content, limits), "text case $i")
        }
    }

    @Test
    fun `commit matches Rust`() {
        val f = load("commit.json")
        assertEquals(f.getValue("tail_words").jsonPrimitive.int, Committer.TAIL_WORDS)
        assertEquals(f.getValue("min_overlap").jsonPrimitive.int, Committer.MIN_OVERLAP)
        for ((i, c) in f.getValue("cases").jsonArray.withIndex()) {
            val committer = Committer()
            for ((j, s) in c.jsonObject.getValue("steps").jsonArray.withIndex()) {
                val step = s.jsonObject
                if (step.containsKey("reset")) {
                    committer.reset()
                } else {
                    val got = committer.commit(step.getValue("commit").jsonPrimitive.content)
                    assertEquals(step.getValue("new").jsonPrimitive.content, got, "commit case $i step $j")
                }
            }
        }
    }

    @Test
    fun `queue and silence gate match Rust`() {
        val f = load("queue.json")
        for ((i, c) in f.getValue("cases").jsonArray.withIndex()) {
            val o = c.jsonObject
            val q = AudioQueue(o.getValue("capacity").jsonPrimitive.int)
            for ((j, s) in o.getValue("steps").jsonArray.withIndex()) {
                val step = s.jsonObject
                when {
                    step.containsKey("push") -> q.push(floats(step, "push"))
                    step.containsKey("pop") ->
                        assertArrayEquals(floats(step, "got"), q.pop(step.getValue("pop").jsonPrimitive.int), "queue case $i step $j")
                    else -> q.dropOldest(step.getValue("drop_oldest").jsonPrimitive.int)
                }
                fun n(k: String) = step.getValue(k).jsonPrimitive.long
                assertEquals(n("len"), q.size.toLong(), "len, case $i step $j")
                assertEquals(n("pushed"), q.pushed, "pushed, case $i step $j")
                assertEquals(n("dropped"), q.dropped, "dropped, case $i step $j")
                assertEquals(n("popped"), q.popped, "popped, case $i step $j")
            }
        }
        for ((i, g) in f.getValue("is_silent").jsonArray.withIndex()) {
            val o = g.jsonObject
            val t = o.getValue("threshold").jsonPrimitive.double.toFloat()
            assertEquals(o.getValue("silent").jsonPrimitive.boolean, isSilent(floats(o, "pcm"), t), "is_silent case $i")
        }
    }
}
