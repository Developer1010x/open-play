package org.openplay.core.camera

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.putJsonObject
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.Outcome
import org.openplay.core.abilities.PromptId
import org.openplay.core.abilities.RememberedDevices
import org.openplay.core.abilities.RequestError
import org.openplay.core.abilities.RequestResult
import org.openplay.core.abilities.Scope
import java.io.File

/**
 * Replays fixtures/camera/params.json, frames.json and session.json, written by
 * crates/abilities/openplay-abilities/tests/camera_fixtures.rs. A change to the
 * Rust rules or to this port makes one of these fail.
 */
class CameraFixturesTest {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "camera").also { require(it.isDirectory) { "no fixtures at $it" } }
    }

    private fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    private fun JsonObject.num(k: String) = getValue(k).jsonPrimitive.long

    private fun JsonObject.objects(k: String) = getValue(k).jsonArray.map { it.jsonObject }

    @Test
    fun `limits match Rust`() {
        val l = load("params.json").getValue("limits").jsonObject
        assertEquals(l.num("min_width"), CameraLimits.MIN_WIDTH.toLong())
        assertEquals(l.num("max_width"), CameraLimits.MAX_WIDTH.toLong())
        assertEquals(l.num("min_height"), CameraLimits.MIN_HEIGHT.toLong())
        assertEquals(l.num("max_height"), CameraLimits.MAX_HEIGHT.toLong())
        assertEquals(l.num("min_fps"), CameraLimits.MIN_FPS.toLong())
        assertEquals(l.num("max_fps"), CameraLimits.MAX_FPS.toLong())
        assertEquals(l.num("min_bitrate_kbps"), CameraLimits.MIN_BITRATE_KBPS.toLong())
        assertEquals(l.num("max_bitrate_kbps"), CameraLimits.MAX_BITRATE_KBPS.toLong())
        val d = load("frames.json").getValue("watchdog_default").jsonObject
        val k = WatchdogConfig()
        assertEquals(d.num("stall_ms"), k.stallMs)
        assertEquals(d.num("max_frame_bytes"), k.maxFrameBytes.toLong())
        assertEquals(d.num("max_bad_in_row"), k.maxBadInRow.toLong())
    }

    @Test
    fun `stream parameters are judged as Rust judges them`() {
        val cases = load("params.json").objects("cases")
        assertTrue(cases.size >= 30, "too few cases: ${cases.size}")
        for (c in cases) {
            val name = c.str("name")
            val i = c.getValue("input").jsonObject
            val args = listOf(i.num("width"), i.num("height"), i.num("fps"), i.num("bitrate_kbps"))
            val got = StreamParams.check(i.str("codec"), args[0], args[1], args[2], args[3])
            when (c.str("expect")) {
                "ok" -> {
                    assertNull(got, name)
                    val p = StreamParams.of(i.str("codec"), args[0], args[1], args[2], args[3])
                    assertEquals(args, listOf(p.width, p.height, p.fps, p.bitrateKbps).map { it.toLong() }, name)
                }
                else -> {
                    assertEquals(c.str("error"), got?.rustName, name)
                    assertEquals(c.str("message"), got?.message, name)
                }
            }
        }
    }

    private fun queueState(q: FrameQueue): JsonObject = buildJsonObject {
        put("len", q.size)
        put("pushed", q.counters.pushed)
        put("delivered", q.counters.delivered)
        put("dropped_oldest", q.counters.droppedOldest)
    }

    @Test
    fun `the frame queue drops and counts as Rust does`() {
        val queues = load("frames.json").objects("queues")
        assertTrue(queues.size >= 4)
        for (c in queues) {
            val name = c.str("name")
            val q = FrameQueue(c.num("capacity").toInt())
            for ((n, s) in c.objects("steps").withIndex()) {
                val result: JsonElement = when (s.str("op")) {
                    "push" -> {
                        q.push(Frame(byteArrayOf(s.num("byte").toByte())))
                        JsonNull
                    }
                    "pop" -> q.pop()?.let { JsonPrimitive(it.bytes()[0].toInt() and 0xFF) } ?: JsonNull
                    "clear" -> {
                        q.clear()
                        JsonNull
                    }
                    else -> error("$name: unknown op")
                }
                assertEquals(s.getValue("result"), result, "$name step $n")
                assertEquals(s.getValue("after"), queueState(q), "$name step $n")
            }
        }
    }

    @Test
    fun `the watchdog refuses and stalls as Rust does`() {
        val dogs = load("frames.json").objects("watchdogs")
        assertTrue(dogs.size >= 8)
        for (c in dogs) {
            val name = c.str("name")
            val k = c.getValue("config").jsonObject
            val cfg = WatchdogConfig(k.num("stall_ms"), k.num("max_frame_bytes").toInt(), k.num("max_bad_in_row").toInt())
            val p = StreamParams.of("h264", 1280, 720, c.num("fps"), 4000)
            val w = Watchdog(cfg, p, c.num("start"))
            for ((n, s) in c.objects("steps").withIndex()) {
                val now = s.num("now")
                when (s.str("op")) {
                    "admit" -> {
                        val want = s.getValue("results").jsonArray.map { it.jsonPrimitive.content }
                        val len = s.num("len").toInt()
                        val got = want.map { w.admit(len, now)?.rustName ?: "ok" }
                        assertEquals(want, got, "$name step $n")
                    }
                    "stalled" -> assertEquals(s.getValue("result").jsonPrimitive.boolean, w.isStalled(now), "$name step $n")
                    else -> error("$name: unknown op")
                }
                val after = buildJsonObject {
                    put("misbehaving", w.isMisbehaving)
                    put("refused_empty", w.refusedEmpty)
                    put("refused_large", w.refusedLarge)
                    put("refused_fast", w.refusedFast)
                }
                assertEquals(s.getValue("after"), after, "$name step $n")
            }
        }
    }

    /** Rust's `FakeCamera` with the device policy folded into [refusal]. */
    private class FakeSink(private val refused: DeviceError?, private val failWrites: Boolean) : CameraSink {
        override var isOpen = false
        var opens = 0L
        var closes = 0L
        var written = 0L

        override fun refusal() = refused

        override fun open(params: StreamParams): DeviceError? {
            if (isOpen) return DeviceError.ALREADY_OPEN
            isOpen = true
            opens += 1
            return null
        }

        override fun write(frame: ByteArray): DeviceError? {
            if (!isOpen || failWrites) return DeviceError.IO
            written += 1
            return null
        }

        override fun close() {
            if (isOpen) {
                isOpen = false
                closes += 1
            }
        }
    }

    private fun stateName(s: CameraState) = when (s) {
        CameraState.Idle -> "idle"
        CameraState.Asked -> "asked"
        CameraState.Allowed -> "allowed"
        CameraState.Streaming -> "streaming"
        is CameraState.Stopped -> "stopped:${s.reason.rustName}"
    }

    @Test
    fun `the session runs as Rust's CameraLink does, step by step`() {
        val file = load("session.json")
        val pj = file.getValue("params").jsonObject
        val params = StreamParams.of(pj.str("codec"), pj.num("width"), pj.num("height"), pj.num("fps"), pj.num("bitrate_kbps"))
        val cases = file.objects("cases")
        assertTrue(cases.size >= 20, "too few cases: ${cases.size}")
        val a = "openplay-0123456789abcdef0123456789abcdef"
        val b = "openplay-fedcba9876543210fedcba9876543210"
        for (c in cases) {
            val name = c.str("name")
            val sink = when (val d = c.str("device")) {
                "ok" -> FakeSink(null, false)
                "fail_writes" -> FakeSink(null, true)
                else -> FakeSink(DeviceError.entries.single { it.rustName == d }, false)
            }
            val ab = Abilities(RememberedDevices { false })
            val link = CameraLink(sink)
            val prompts = ArrayList<PromptId?>()
            for ((n, s) in c.objects("steps").withIndex()) {
                val where = "$name step $n (${s.str("op")})"
                var prompt: PromptId? = null
                val result: JsonElement = when (s.str("op")) {
                    "ask" -> when (val r = link.ask(ab, s.str("device"), s.str("name"))) {
                        is AskResult.Asked -> {
                            prompt = r.prompt
                            JsonPrimitive("ok")
                        }
                        is AskResult.Refused -> JsonPrimitive(
                            when (val e = r.error) {
                                AskError.Busy -> "busy"
                                is AskError.Request -> when (val q = e.error) {
                                    is RequestError.Invalid -> "invalid:${q.reason}"
                                    else -> "request:$q"
                                }
                            },
                        )
                    }
                    "decide" -> {
                        val id = prompts[s.num("step").toInt()] ?: error("$where: that step opened no prompt")
                        JsonPrimitive(link.decide(ab, id, s.getValue("allow").jsonPrimitive.boolean).name.lowercase())
                    }
                    "start" -> JsonPrimitive(
                        when (val r = link.start(ab, s.str("device"), params, s.num("now"))) {
                            StartResult.Started -> "ok"
                            StartResult.NotAllowed -> "not_allowed"
                            is StartResult.Device -> "device:${r.error.rustName}"
                        },
                    )
                    "frame" -> JsonArray(
                        List(s.num("count").toInt()) {
                            val f = Frame(ByteArray(s.num("len").toInt()) { 0x65 })
                            JsonPrimitive(
                                when (val r = link.onFrame(ab, s.str("device"), f, s.num("now"))) {
                                    FrameResult.Accepted -> "ok"
                                    FrameResult.NotStreaming -> "not_streaming"
                                    FrameResult.NotOwner -> "not_owner"
                                    is FrameResult.Refused -> "refused:${r.why.rustName}"
                                    is FrameResult.Ended -> "ended:${r.reason.rustName}"
                                },
                            )
                        },
                    )
                    "pump" -> JsonPrimitive(link.pump(ab))
                    "tick" -> JsonPrimitive(link.tick(ab, s.num("now")))
                    "stop" -> JsonPrimitive(link.stop(ab, s.str("device")))
                    "end_session" -> JsonPrimitive(link.endSession(ab, s.str("device")))
                    "revoke" -> JsonPrimitive(ab.stop(s.str("device"), Ability.CAMERA))
                    "other_prompt" -> {
                        val dev = s.str("device")
                        val r = ab.request(dev, if (dev == a) "Phone A" else "Phone B", Ability.CLIPBOARD, Scope.SESSION)
                        prompt = (r as? RequestResult.Prompted)?.prompt?.id
                        JsonPrimitive(if (prompt != null) "ok" else "refused")
                    }
                    "leftover_grant" -> {
                        val dev = s.str("device")
                        val r = ab.request(dev, if (dev == a) "Phone A" else "Phone B", Ability.CAMERA, Scope.SESSION)
                        val id = (r as? RequestResult.Prompted)?.prompt?.id
                        JsonPrimitive(id != null && ab.decide(id, true) is Outcome.Granted)
                    }
                    else -> error("$where: unknown op")
                }
                prompts.add(prompt)
                assertEquals(s.getValue("result"), result, where)
                val after = buildJsonObject {
                    put("state", stateName(link.state))
                    put("indicator", link.indicator)
                    putJsonArray("granted") {
                        add(JsonPrimitive(ab.isGranted(a, Ability.CAMERA)))
                        add(JsonPrimitive(ab.isGranted(b, Ability.CAMERA)))
                    }
                    val p = ab.prompt
                    if (p == null) {
                        put("prompt", JsonNull)
                    } else {
                        putJsonObject("prompt") {
                            put("device", p.deviceId)
                            put("ability", p.ability.wire)
                        }
                    }
                    putJsonObject("camera") {
                        put("open", sink.isOpen)
                        put("opens", sink.opens)
                        put("closes", sink.closes)
                        put("frames_written", sink.written)
                    }
                    putJsonObject("queue") {
                        put("len", link.queue.size)
                        put("pushed", link.queue.counters.pushed)
                        put("delivered", link.queue.counters.delivered)
                        put("dropped_oldest", link.queue.counters.droppedOldest)
                    }
                }
                assertEquals(s.getValue("after"), after, where)
            }
        }
    }
}
