package org.openplay.core.input

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.double
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.InputEvent
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import java.io.File

/**
 * Replays fixtures/input/wire.json, written by
 * crates/abilities/openplay-abilities/tests/input_fixtures.rs: every message
 * the phone writes, byte for byte, and what the computer's reader makes of
 * each input, so a Kotlin reader agrees with Rust's on every case.
 */
class InputWireFixturesTest {
    private val wire: JsonObject by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        Json.parseToJsonElement(File(path, "input/wire.json").readText()).jsonObject
    }

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    private fun delta(o: JsonObject, k: String): Double {
        val p = o.getValue(k).jsonPrimitive
        return when {
            !p.isString -> p.double
            p.content == "NaN" -> Double.NaN
            p.content == "Infinity" -> Double.POSITIVE_INFINITY
            p.content == "-Infinity" -> Double.NEGATIVE_INFINITY
            else -> error("bad delta ${p.content}")
        }
    }

    /** A Rust `u32` as Kotlin's `Int`, bit for bit. */
    private fun u32(o: JsonObject) = o.getValue("code").jsonPrimitive.long.also { require(it in 0..0xFFFF_FFFFL) }.toInt()

    private fun event(o: JsonObject): InputEvent? = when (o.str("kind")) {
        "key" -> InputEvent.Key(u32(o), o.getValue("pressed").jsonPrimitive.boolean)
        "button" -> InputEvent.Button(u32(o), o.getValue("pressed").jsonPrimitive.boolean)
        "motion" -> InputEvent.PointerMotion(delta(o, "dx"), delta(o, "dy"))
        "scroll" -> InputEvent.Scroll(delta(o, "dx"), delta(o, "dy"))
        "heartbeat", "release_all" -> null
        else -> error("unknown kind ${o.str("kind")}")
    }

    private fun message(o: JsonObject): InputMessage = when (o.str("kind")) {
        "heartbeat" -> InputMessage.Heartbeat
        "release_all" -> InputMessage.ReleaseAll
        else -> InputMessage.Event(event(o)!!)
    }

    private fun unhex(s: String) = ByteArray(s.length / 2) { s.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }

    @Test
    fun `the constants match Rust`() {
        assertEquals(InputWire.LABEL, wire.str("label"))
        assertEquals(InputWire.HEARTBEAT_INTERVAL_MS, wire.getValue("heartbeat_interval_ms").jsonPrimitive.long)
        assertEquals(InputWire.UNITS_PER_PIXEL, wire.getValue("units_per_pixel").jsonPrimitive.double)
        assertEquals(InputWire.MAX_MESSAGE_BYTES.toLong(), wire.getValue("max_message_bytes").jsonPrimitive.long)
        assertEquals(InputWire.MAX_CONTROL_PER_WINDOW.toLong(), wire.getValue("max_control_per_window").jsonPrimitive.long)
        assertEquals(InputLimits.WINDOW_MS, wire.getValue("window_ms").jsonPrimitive.long)
    }

    @Test
    fun `every message is written byte for byte as Rust writes it`() {
        for (c in wire.getValue("encode").jsonArray.map { it.jsonObject }) {
            val e = c.getValue("event").jsonObject
            val name = c.str("name")
            val got: Any = when (e.str("kind")) {
                "heartbeat" -> hex(InputWire.heartbeat())
                "release_all" -> hex(InputWire.releaseAll())
                else -> when (val r = InputWire.encode(OutboundInput(event(e)!!))) {
                    is InputWire.Encoded.Bytes -> hex(r.bytes)
                    is InputWire.Encoded.Refused -> JsonPrimitive(r.error.rustName)
                }
            }
            val want: Any = c["wire"]?.jsonPrimitive?.content ?: c.getValue("error")
            assertEquals(want, got, name)
        }
    }

    @Test
    fun `every input is read as Rust reads it`() {
        for (c in wire.getValue("decode").jsonArray.map { it.jsonObject }) {
            val got = InputReader(0).read(unhex(c.str("wire")), 0)
            val want = c["read"]?.let { message(it.jsonObject) }
                ?: InputMessage.Broken(InputWireError.entries.single { it.rustName == c.str("error") })
            assertEquals(want, got, c.str("name"))
            if (got is InputMessage.Event) {
                val e = got.event
                if (e is InputEvent.PointerMotion) assertTrue(e.dx.isFinite() && e.dy.isFinite())
            }
        }
    }

    @Test
    fun `heartbeats are counted in the same windows`() {
        val reader = InputReader(0)
        for (s in wire.getValue("control_script").jsonArray.map { it.jsonObject }) {
            val got = reader.read(unhex(s.str("wire")), s.getValue("now").jsonPrimitive.long)
            val r = s.getValue("result").jsonObject
            val want = r["error"]?.let { e -> InputMessage.Broken(InputWireError.entries.single { it.rustName == e.jsonPrimitive.content }) }
                ?: message(r)
            assertEquals(want, got, "at ${s.getValue("now")}")
        }
    }

    /** A data channel that keeps what it was given; [busy] refuses for a while. */
    private class FakeChannel : DataChannel {
        val sent = mutableListOf<ByteArray>()
        var busy = false
        var gone = false
        override val label = "input"

        override fun send(message: ByteArray): SendResult = when {
            gone -> SendResult.CLOSED
            busy -> SendResult.BUSY
            else -> SendResult.SENT.also { sent += message }
        }

        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {}

        override fun close() {
            gone = true
        }
    }

    @Test
    fun `the channel sends events, heartbeats when quiet, and keeps order while busy`() {
        val ch = FakeChannel()
        var closed = 0
        val input = InputChannel(ch, now = 0) { closed++ }
        input.send(OutboundInput(InputEvent.Button(InputLimits.BTN_LEFT, true)))
        assertEquals(listOf("02011001"), ch.sent.map(::hex))
        input.tick(1_999)
        assertEquals(1, ch.sent.size, "no heartbeat before the interval")
        input.tick(2_000)
        assertEquals("05", hex(ch.sent.last()))
        // Busy: the release waits, in order, and is not lost.
        ch.busy = true
        input.send(OutboundInput(InputEvent.PointerMotion(1.0, 0.0)))
        input.send(OutboundInput(InputEvent.Button(InputLimits.BTN_LEFT, false)))
        input.tick(2_100)
        ch.busy = false
        input.tick(2_200)
        assertEquals(listOf("02011001", "05", "0300400000", "02011000"), ch.sent.map(::hex))
        // What the wire cannot carry is dropped and counted.
        input.send(OutboundInput(InputEvent.PointerMotion(Double.NaN, 0.0)))
        assertEquals(1L, input.refused)
        input.sendReleaseAll()
        assertEquals("06", hex(ch.sent.last()))
        // The channel goes away: told once, nothing more sent.
        ch.gone = true
        input.send(OutboundInput(InputEvent.Scroll(0.0, 1.0)))
        input.send(OutboundInput(InputEvent.Scroll(0.0, 1.0)))
        assertEquals(1, closed)
        assertTrue(input.closed)
    }

    @Test
    fun `a slow channel gives up old input and sends release-all instead`() {
        // Too many waiting: everything waiting becomes one release-all, then newer input follows.
        val ch = FakeChannel()
        val input = InputChannel(ch, now = 0)
        ch.busy = true
        input.send(OutboundInput(InputEvent.Key(30, true)))
        repeat(InputChannel.MAX_PENDING) { input.send(OutboundInput(InputEvent.PointerMotion(1.0, 0.0))) }
        ch.busy = false
        input.tick(10)
        assertEquals(listOf("06", "0300400000"), ch.sent.map(::hex))
        assertEquals(InputChannel.MAX_PENDING.toLong(), input.dropped)

        // Waiting too long: the same, even with few messages, and no heartbeat jumps the queue.
        val ch2 = FakeChannel()
        val input2 = InputChannel(ch2, now = 0)
        ch2.busy = true
        input2.send(OutboundInput(InputEvent.Key(30, true)))
        input2.send(OutboundInput(InputEvent.Key(30, false)))
        input2.tick(InputChannel.MAX_WAIT_MS + 1)
        ch2.busy = false
        input2.tick(InputChannel.MAX_WAIT_MS + 2)
        assertEquals(listOf("06"), ch2.sent.map(::hex))
        assertEquals(2L, input2.dropped)
        // The computer reads it as a release of everything.
        assertEquals(InputMessage.ReleaseAll, InputReader(0).read(ch2.sent.single(), 0))
    }

    @Test
    fun `a phone's touches reach the computer's reader unchanged`() {
        val ch = FakeChannel()
        val touch = TouchControl(InputChannel(ch, now = 0), ContentRect(0.0, 0.0, 1000.0, 500.0))
        touch.arm(AuthenticatedGranted.of(org.openplay.core.abilities.Ability.INPUT, true)!!)
        touch.start(0)
        touch.onTouch(Touch.Down(1, 100.0, 100.0), 0)
        touch.onTouch(Touch.Up(1), 50)
        val reader = InputReader(0)
        val read = ch.sent.map { reader.read(it, 50) }
        assertEquals(
            listOf(
                InputMessage.Event(InputEvent.Button(InputLimits.BTN_LEFT, true)),
                InputMessage.Event(InputEvent.Button(InputLimits.BTN_LEFT, false)),
            ),
            read,
        )
    }

    /** Kinds are frozen: an incompatible change is a new ability name (docs/architecture.md). */
    @Test
    fun `the kinds are exactly the frozen set`() {
        for (b in 0..255) {
            val r = InputReader(0).read(byteArrayOf(b.toByte()), 0)
            val unknown = r is InputMessage.Broken && r.error == InputWireError.UNKNOWN_KIND
            assertEquals(b !in 1..6, unknown, "kind $b: kinds are frozen; a new format needs a new ability name")
        }
    }
}
