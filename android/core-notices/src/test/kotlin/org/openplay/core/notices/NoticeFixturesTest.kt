package org.openplay.core.notices

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assertions.fail
import org.junit.jupiter.api.Test
import java.io.File

/**
 * Replays fixtures/notices/sanitize.json and sync.json, written by
 * crates/abilities/openplay-abilities/tests/notice_fixtures.rs. A change to the
 * Rust rules or to this port makes one of these fail.
 */
class NoticeFixturesTest {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "notices").also { require(it.isDirectory) { "no fixtures at $it" } }
    }

    private fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    private fun raw(o: JsonObject) = RawNotice(
        id = o.str("id"),
        appId = o.str("app_id"),
        appLabel = o.str("app_label"),
        title = o.str("title"),
        body = o.str("body"),
        postedAtMs = o.getValue("posted_at_ms").jsonPrimitive.long,
    )

    private fun error(o: JsonObject): NoticeError {
        val kind = NoticeError.Kind.valueOf(o.str("kind").uppercase())
        val field = o.getValue("field").takeIf { it != JsonNull }?.jsonPrimitive?.content
        return NoticeError(kind, field?.let { f -> NoticeField.entries.single { it.rustName == f } })
    }

    @Test
    fun `limits match Rust`() {
        for (file in listOf("sanitize.json", "sync.json")) {
            val l = load(file).getValue("limits").jsonObject
            fun n(k: String) = l.getValue(k).jsonPrimitive.long
            assertEquals(n("max_id_chars"), NoticeLimits.MAX_ID_CHARS.toLong())
            assertEquals(n("max_app_id_chars"), NoticeLimits.MAX_APP_ID_CHARS.toLong())
            assertEquals(n("max_app_label_chars"), NoticeLimits.MAX_APP_LABEL_CHARS.toLong())
            assertEquals(n("max_title_chars"), NoticeLimits.MAX_TITLE_CHARS.toLong())
            assertEquals(n("max_body_chars"), NoticeLimits.MAX_BODY_CHARS.toLong())
            assertEquals(n("max_raw_field_bytes"), NoticeLimits.MAX_RAW_FIELD_BYTES.toLong())
            assertEquals(n("max_allowed_apps"), NoticeLimits.MAX_ALLOWED_APPS.toLong())
            assertEquals(n("max_queue"), NoticeLimits.MAX_QUEUE.toLong())
            assertEquals(n("max_shown_tracked"), NoticeLimits.MAX_SHOWN_TRACKED.toLong())
            assertEquals(n("rate_window_ms"), NoticeLimits.RATE_WINDOW_MS)
            assertEquals(n("global_rate_max"), NoticeLimits.GLOBAL_RATE_MAX.toLong())
            assertEquals(n("per_app_rate_max"), NoticeLimits.PER_APP_RATE_MAX.toLong())
        }
    }

    @Test
    fun `sanitize gives what Rust gives`() {
        val cases = load("sanitize.json").getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.size >= 30, "too few cases: ${cases.size}")
        for (c in cases) {
            val name = c.str("name")
            val input = raw(c.getValue("input").jsonObject)
            when (c.str("expect")) {
                "ok" -> {
                    val got = try {
                        sanitize(input)
                    } catch (e: NoticeException) {
                        fail<Notice>("$name: refused with ${e.error}")
                    }
                    val want = raw(c.getValue("notice").jsonObject)
                    assertEquals(want, RawNotice(got.id, got.appId, got.appLabel, got.title, got.body, got.postedAtMs), name)
                    // What the phone sends is cleaned again on the computer: no change.
                    assertEquals(got, sanitize(want), "$name: not idempotent")
                }
                "refused" -> {
                    val e = try {
                        sanitize(input)
                        fail<NoticeException>("$name: accepted, Rust refuses it")
                    } catch (e: NoticeException) {
                        e
                    }
                    assertEquals(error(c.getValue("error").jsonObject), e.error, name)
                }
                else -> fail("$name: unknown expect")
            }
        }
    }

    @Test
    fun `scripted runs give what Rust gives`() {
        val cases = load("sync.json").getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.size >= 10, "too few cases: ${cases.size}")
        for (c in cases) {
            val name = c.str("name")
            var now = 0L
            val source = NoticeSource(clock = { now })
            for ((i, stepEl) in c.getValue("steps").jsonArray.withIndex()) {
                val step = stepEl.jsonObject
                val at = "$name step $i (${step.str("op")})"
                when (step.str("op")) {
                    "grant" -> source.grant()
                    "revoke" -> source.revoke()
                    "allow" -> {
                        val got = try {
                            source.allowApp(step.str("app_id"))
                            "ok"
                        } catch (e: AllowException) {
                            if (e.full) "full" else "invalid"
                        }
                        assertEquals(step.str("result"), got, at)
                    }
                    "disallow" -> {
                        val (was, _) = source.disallowApp(step.str("app_id"))
                        assertEquals(step.getValue("result").jsonPrimitive.boolean, was, at)
                    }
                    "post" -> {
                        now = step.getValue("at_ms").jsonPrimitive.long
                        val out = source.post(raw(step.getValue("notice").jsonObject))
                        val got = when (out) {
                            is Outcome.Send -> "accepted"
                            is Outcome.Dropped -> out.reason.name.lowercase()
                            Outcome.NothingToSend -> "nothing"
                        }
                        assertEquals(step.str("result"), got, at)
                        if (got == "invalid") {
                            assertEquals(error(step.getValue("error").jsonObject), (out as Outcome.Dropped).error, at)
                        }
                    }
                    "withdraw" -> {
                        // Rust answers from the computer's queue; the phone from
                        // what it sent. In these runs nothing is evicted or failed,
                        // so the two agree exactly.
                        val id = step.str("id")
                        val got = when (val out = source.withdraw(id)) {
                            is Outcome.Send -> {
                                assertEquals(listOf(NoticeMessage.Withdraw(id)), out.messages, at)
                                "withdrawn"
                            }
                            Outcome.NothingToSend -> "nothing_to_withdraw"
                            is Outcome.Dropped -> out.reason.name.lowercase()
                        }
                        assertEquals(step.str("result"), got, at)
                    }
                    else -> fail("$at: unknown op")
                }
            }
        }
    }
}
