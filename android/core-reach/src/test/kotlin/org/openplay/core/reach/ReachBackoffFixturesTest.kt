package org.openplay.core.reach

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File

/**
 * Replays `fixtures/reach/backoff.json`, the receiver's waits between two Reach
 * IDs, written by `reach_backoff_fixtures` in
 * crates/apps/openplay-receiver/src/net/reach/tests.rs.
 */
class ReachBackoffFixturesTest {
    private val file: JsonObject = run {
        val dir = System.getProperty("openplay.fixtures") ?: error("openplay.fixtures is not set; run the tests through Gradle")
        Json.parseToJsonElement(File(dir, "reach/backoff.json").readText()).jsonObject
    }

    private fun ms(key: String) = file.getValue(key).jsonPrimitive.long

    @Test
    fun `the default timing is Rust's`() {
        assertEquals(
            ReachTiming(ms("after_cast_ms"), ms("first_ms"), ms("max_ms"), ms("settle_ms"), ms("poll_ms")),
            ReachTiming(),
        )
    }

    @Test
    fun `the wait doubles after each refusal up to the limit, and starts again after a sender came in`() {
        val timing = ReachTiming()
        val backoff = ReachBackoff()
        val steps = file.getValue("steps").jsonArray.map { it.jsonObject }
        assertTrue(steps.size >= 10)
        steps.forEachIndexed { i, step ->
            val got = when (val what = step.getValue("do").jsonPrimitive.content) {
                "refused" -> backoff.next(timing)
                "let_in" -> {
                    backoff.reset()
                    timing.afterCastMs
                }
                else -> error("unknown step $what")
            }
            assertEquals(step.getValue("wait_ms").jsonPrimitive.long, got, "step $i")
        }
        repeat(1_000) { backoff.next(timing) }
        assertEquals(ms("after_u32_max_refusals_ms"), backoff.next(timing), "many refusals must never wrap round to a short wait")
    }
}
