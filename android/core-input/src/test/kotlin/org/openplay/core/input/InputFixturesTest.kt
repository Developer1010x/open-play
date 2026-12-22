package org.openplay.core.input

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.double
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.InputEvent
import java.io.File

/**
 * Replays fixtures/input/limits.json and sender.json, written by
 * crates/abilities/openplay-abilities/tests/input_fixtures.rs. A change to the
 * Rust rules or to this port makes one of these fail. Input events have no
 * wire format yet, so the event notation in the files is a test notation.
 */
class InputFixturesTest {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "input").also { require(it.isDirectory) { "no fixtures at $it" } }
    }

    private fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    /** A Rust `u32` as Kotlin's `Int`, bit for bit. */
    private fun JsonObject.u32(k: String): Int {
        val v = getValue(k).jsonPrimitive.long
        require(v in 0..0xFFFF_FFFFL) { "not a u32: $v" }
        return v.toInt()
    }

    private fun event(o: JsonObject): InputEvent = when (o.str("kind")) {
        "key" -> InputEvent.Key(o.u32("code"), o.getValue("pressed").jsonPrimitive.boolean)
        "button" -> InputEvent.Button(o.u32("code"), o.getValue("pressed").jsonPrimitive.boolean)
        "pointer_motion" -> InputEvent.PointerMotion(o.getValue("dx").jsonPrimitive.double, o.getValue("dy").jsonPrimitive.double)
        "scroll" -> InputEvent.Scroll(o.getValue("dx").jsonPrimitive.double, o.getValue("dy").jsonPrimitive.double)
        else -> error("unknown event kind ${o.str("kind")}")
    }

    private fun event(e: JsonElement) = event(e.jsonObject)

    @Test
    fun `limits match Rust`() {
        val f = load("limits.json")
        val l = f.getValue("limits").jsonObject
        fun n(k: String) = l.getValue(k).jsonPrimitive.long
        fun d(k: String) = l.getValue(k).jsonPrimitive.double
        assertEquals(n("max_held"), InputLimits.MAX_HELD.toLong())
        assertEquals(n("window_ms"), InputLimits.WINDOW_MS)
        assertEquals(n("motion_budget"), InputLimits.MOTION_BUDGET.toLong())
        assertEquals(n("key_budget"), InputLimits.KEY_BUDGET.toLong())
        assertEquals(n("button_budget"), InputLimits.BUTTON_BUDGET.toLong())
        assertEquals(n("motion_tick_ms"), InputLimits.MOTION_TICK_MS)
        assertEquals(d("max_motion_per_event"), InputLimits.MAX_MOTION_PER_EVENT)
        assertEquals(d("max_motion_per_tick"), InputLimits.MAX_MOTION_PER_TICK)
        assertEquals(d("max_scroll_per_event"), InputLimits.MAX_SCROLL_PER_EVENT)
        assertEquals(n("btn_first"), InputLimits.BTN_FIRST.toLong())
        assertEquals(n("btn_last"), InputLimits.BTN_LAST.toLong())
        assertEquals(11, l.size, "a limit was added in Rust; port it and pin it here")

        val c = f.getValue("config_default").jsonObject
        fun m(k: String) = c.getValue(k).jsonPrimitive.long
        assertEquals(m("watchdog_release_ms"), InputLimits.WATCHDOG_RELEASE_MS)
        assertEquals(m("watchdog_end_ms"), InputLimits.WATCHDOG_END_MS)
        assertEquals(m("idle_end_ms"), InputLimits.IDLE_END_MS)
        assertEquals(m("start_timeout_ms"), InputLimits.START_TIMEOUT_MS)
        assertEquals(m("flood_windows"), InputLimits.FLOOD_WINDOWS.toLong())
        assertEquals(5, c.size, "a setting was added in Rust; port it and pin it here")
    }

    @Test
    fun `the host plays the same buttons`() {
        val cases = load("limits.json").getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.size >= 15, "too few cases: ${cases.size}")
        for (c in cases) {
            val code = c.u32("code")
            val want = when (c.str("expect")) {
                "ok" -> null
                else -> Reject.valueOf(c.str("reject").uppercase())
            }
            assertEquals(want, checkButton(code), "button ${Integer.toUnsignedString(code)}")
        }
    }

    @Test
    fun `SenderInput gives what Rust gives`() {
        val cases = load("sender.json").getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.size >= 7, "too few cases: ${cases.size}")
        var steps = 0
        for (c in cases) {
            val name = c.str("name")
            val s = SenderInput()
            for ((i, stepEl) in c.getValue("steps").jsonArray.withIndex()) {
                val step = stepEl.jsonObject
                val at = "$name, step $i (${step.str("op")})"
                val want = step.getValue("result").jsonObject
                when (step.str("op")) {
                    "arm" -> {
                        val ability = Ability.entries.single { it.wire == step.str("ability") }
                        val grant = AuthenticatedGranted.of(ability, step.getValue("proof_verified").jsonPrimitive.boolean)
                        val got = when {
                            grant == null -> "no_grant"
                            else -> s.arm(grant)?.name?.lowercase() ?: "ok"
                        }
                        assertEquals(want.expectOrError(), got, at)
                    }
                    "begin_capture" -> assertEquals(want.expectOrError(), s.beginCapture()?.name?.lowercase() ?: "ok", at)
                    "capture" -> {
                        val got = s.capture(event(step.getValue("event")))
                        when (want.str("expect")) {
                            "send" -> assertEquals(event(want.getValue("event")), got?.event, at)
                            "none" -> assertEquals(null, got, at)
                            else -> error("$at: unknown expect")
                        }
                    }
                    "release" -> assertEquals(
                        want.getValue("events").jsonArray.map { event(it) },
                        s.release().map { it.event },
                        at,
                    )
                    else -> error("$at: unknown op")
                }
                assertEquals(step.str("state"), s.state.name.lowercase(), "$at: state")
                steps++
            }
        }
        assertTrue(steps >= 60, "too few steps: $steps")
    }

    private fun JsonObject.expectOrError(): String =
        if (str("expect") == "error") str("error") else str("expect")
}
