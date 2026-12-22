package org.openplay.core.camera

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.RememberedDevices
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import java.io.File
import java.security.MessageDigest

/**
 * Replays fixtures/camera/wire.json, written by
 * crates/abilities/openplay-abilities/tests/camera_fixtures.rs: every message
 * the phone writes, byte for byte, and what the computer's reader makes of
 * each script of messages. Then a phone and a computer over an in-memory
 * channel.
 */
class CameraWireFixturesTest {
    private val wire: JsonObject by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        Json.parseToJsonElement(File(path, "camera/wire.json").readText()).jsonObject
    }

    private fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content

    private fun JsonObject.num(k: String) = getValue(k).jsonPrimitive.long

    private fun unhex(s: String) = ByteArray(s.length / 2) { s.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }

    private fun pattern(n: Int) = ByteArray(n) { (it % 251).toByte() }

    /** SHA-256 of messages, each preceded by its length as a `u32` (the Rust test's `digest`). */
    private fun digest(messages: List<ByteArray>): String {
        val md = MessageDigest.getInstance("SHA-256")
        for (m in messages) {
            val n = m.size
            md.update(byteArrayOf((n shr 24).toByte(), (n shr 16).toByte(), (n shr 8).toByte(), n.toByte()))
            md.update(m)
        }
        return hex(md.digest())
    }

    private val max: Int get() = wire.num("max_frame_bytes").toInt()

    @Test
    fun `the constants match Rust`() {
        assertEquals(CameraWire.LABEL, wire.str("label"))
        assertEquals(CameraWire.MAX_MESSAGE_BYTES.toLong(), wire.num("max_message_bytes"))
        assertEquals(WatchdogConfig().maxFrameBytes.toLong(), wire.num("max_frame_bytes"))
        assertEquals(hex(CameraWire.started()), wire.str("started"))
    }

    @Test
    fun `every message is written byte for byte as Rust writes it`() {
        for (c in wire.getValue("start").jsonArray.map { it.jsonObject }) {
            val p = c.getValue("params").jsonObject
            val params = StreamParams.of(p.str("codec"), p.num("width"), p.num("height"), p.num("fps"), p.num("bitrate_kbps"))
            assertEquals(c.str("wire"), hex(CameraWire.start(params)))
        }
        val stops = wire.getValue("stop").jsonArray.map { it.jsonObject }
        assertEquals(StopCode.entries.size, stops.size)
        for (c in stops) {
            assertEquals(c.str("wire"), hex(CameraWire.stop(StopCode.entries.single { it.rustName == c.str("code") })))
        }
        for (c in wire.getValue("frames").jsonArray.map { it.jsonObject }) {
            val n = c.num("length").toInt()
            val messages = CameraWire.frame(Frame(pattern(n)), max)
            assertEquals(c.num("count").toInt(), messages.size, "length $n")
            c["wire"]?.let { w -> assertEquals(w.jsonArray.map { it.jsonPrimitive.content }, messages.map(::hex)) }
            c["sha256"]?.let { assertEquals(it.jsonPrimitive.content, digest(messages), "length $n") }
            c["last_length"]?.let { assertEquals(it.jsonPrimitive.int, messages.lastOrNull()?.size ?: 0) }
        }
    }

    private fun fromPhoneJson(r: FromPhone): JsonElement = when (r) {
        FromPhone.Nothing -> JsonPrimitive("nothing")
        is FromPhone.Start -> buildJsonObject {
            put(
                "start",
                buildJsonObject {
                    put("codec", r.request.codec)
                    put("width", r.request.width)
                    put("height", r.request.height)
                    put("fps", r.request.fps)
                    put("bitrate_kbps", r.request.bitrateKbps)
                },
            )
            put("params", r.request.check()?.rustName ?: "ok")
        }
        is FromPhone.FrameArrived -> buildJsonObject {
            put(
                "frame",
                buildJsonObject {
                    put("length", r.frame.size)
                    put("sha256", digest(listOf(r.frame.bytes())))
                },
            )
        }
        is FromPhone.Stop -> buildJsonObject { put("stop", r.code.rustName) }
        is FromPhone.Broken -> buildJsonObject { put("error", r.error.rustName) }
    }

    @Test
    fun `the computer reads every script as Rust does`() {
        for (script in wire.getValue("from_phone").jsonArray.map { it.jsonObject }) {
            val reader = CameraReader(script.num("max_frame_bytes").toInt())
            for ((n, s) in script.getValue("steps").jsonArray.map { it.jsonObject }.withIndex()) {
                val step = s.getValue("step")
                val messages: List<ByteArray> = when {
                    step is JsonPrimitive -> listOf(unhex(step.content))
                    "frame_data_of" in step.jsonObject ->
                        CameraWire.frame(Frame(pattern(step.jsonObject.num("frame_data_of").toInt())), max).drop(1)
                    else -> {
                        val o = step.jsonObject
                        listOf(ByteArray(o.num("length").toInt()) { unhex(o.str("repeat"))[0] })
                    }
                }
                val results = messages.map { fromPhoneJson(reader.read(it)) }
                assertTrue(results.dropLast(1).all { it == JsonPrimitive("nothing") })
                assertEquals(s.getValue("result"), results.last(), "${script.str("name")} step $n")
            }
        }
    }

    @Test
    fun `the phone reads what the computer sends as Rust does`() {
        for (c in wire.getValue("from_computer").jsonArray.map { it.jsonObject }) {
            val got: JsonElement = when (val r = CameraWire.readFromComputer(unhex(c.str("wire")))) {
                FromComputer.Started -> JsonPrimitive("started")
                is FromComputer.Stop -> buildJsonObject { put("stop", r.code.rustName) }
                is FromComputer.Broken -> buildJsonObject { put("error", r.error.rustName) }
            }
            assertEquals(c.getValue("result"), got, c.str("wire"))
        }
    }

    // ── A phone and a computer over an in-memory channel ─────────────────────────

    private class Pipe : DataChannel {
        val sent = ArrayDeque<ByteArray>()
        var listener: ((ByteArray) -> Unit)? = null
        var closed = false
        var busy = false
        override val label = "camera"

        override fun send(message: ByteArray) = when {
            closed -> SendResult.CLOSED
            busy -> SendResult.BUSY
            else -> SendResult.SENT.also { sent.addLast(message) }
        }

        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
            this.listener = listener
        }

        override fun close() {
            closed = true
        }
    }

    private class Capture : CameraCapture {
        override var isOpen = false
        var opened = 0

        override fun open(params: StreamParams): Boolean {
            isOpen = true
            opened++
            return true
        }

        override fun close() {
            isOpen = false
        }
    }

    private class Device : CameraSink {
        override var isOpen = false
        val frames = mutableListOf<ByteArray>()

        override fun refusal(): DeviceError? = null

        override fun open(params: StreamParams): DeviceError? {
            isOpen = true
            return null
        }

        override fun write(frame: ByteArray): DeviceError? {
            frames += frame
            return null
        }

        override fun close() {
            isOpen = false
        }
    }

    private val params = StreamParams.of("h264", 1280, 720, 30, 4000)

    @Test
    fun `the camera opens only after started, frames arrive whole, and a stop from the computer closes it`() {
        var now = 0L
        val ab = Abilities(RememberedDevices { false })
        val device = Device()
        val pc = CameraLink(device)
        val reader = CameraReader(max)
        val capture = Capture()
        val share = CameraShare(capture)
        val pipe = Pipe()
        var endedWith: StopCode? = StopCode.OTHER
        val phone = CameraChannel(pipe, share, { now }) { endedWith = it }

        // Not before the grant: attach refuses and nothing is sent.
        assertTrue(share.request(params))
        assertFalse(phone.attach())
        assertTrue(pipe.sent.isEmpty())

        // The signaling request opened the computer's prompt; the person allows.
        val id = (pc.ask(ab, "phone-a", "Phone A") as AskResult.Asked).prompt
        assertEquals(DecideResult.ALLOWED, pc.decide(ab, id, true))
        assertTrue(share.onAnswer(true))
        assertTrue(phone.attach())
        assertEquals(0, capture.opened, "the camera waits for started")

        // The computer reads start, checks the parameters, opens the device.
        val start = reader.read(pipe.sent.removeFirst()) as FromPhone.Start
        assertEquals(StartResult.Started, pc.start(ab, "phone-a", start.request.params(), now))
        phone.onMessage(CameraWire.started())
        assertEquals(1, capture.opened)

        // Frames of several sizes cross whole.
        val sizes = listOf(5, 16_383, 16_384, 40_000)
        for (n in sizes) {
            now += 40
            assertEquals(ShareFrameResult.QUEUED, phone.onEncodedFrame(Frame(pattern(n))))
            phone.pump()
            while (pipe.sent.isNotEmpty()) {
                val r = reader.read(pipe.sent.removeFirst())
                if (r is FromPhone.FrameArrived) assertEquals(FrameResult.Accepted, pc.onFrame(ab, "phone-a", r.frame, now))
                assertFalse(r is FromPhone.Broken)
            }
            pc.pump(ab)
        }
        assertEquals(sizes, device.frames.map { it.size })
        assertTrue(device.frames.last().contentEquals(pattern(40_000)))

        // Stop on the computer: the phone closes its camera and the channel.
        phone.onMessage(CameraWire.stop(StopCode.STOPPED))
        assertFalse(capture.isOpen)
        assertTrue(pipe.closed)
        assertEquals(StopCode.STOPPED, endedWith)
        assertEquals(CameraState.Stopped(StopReason.STOPPED), share.state)
    }

    @Test
    fun `stop on the phone tells the computer, and nonsense from the computer ends the share`() {
        val share = CameraShare(Capture())
        val pipe = Pipe()
        val phone = CameraChannel(pipe, share, { 0L })
        share.request(params)
        share.onAnswer(true)
        phone.attach()
        phone.onMessage(CameraWire.started())
        phone.stop()
        assertEquals("0301", hex(pipe.sent.last()))
        assertTrue(pipe.closed)

        val share2 = CameraShare(Capture())
        val pipe2 = Pipe()
        val phone2 = CameraChannel(pipe2, share2, { 0L })
        share2.request(params)
        share2.onAnswer(true)
        phone2.attach()
        phone2.onMessage(byteArrayOf(0x04, 0, 0, 0, 1))
        assertTrue(pipe2.closed)
        assertFalse(share2.isCameraOn)
        assertEquals(CameraState.Stopped(StopReason.SESSION_ENDED), share2.state)
    }

    @Test
    fun `a second started from the computer ends the share and closes the camera`() {
        val capture = Capture()
        val share = CameraShare(capture)
        val pipe = Pipe()
        var endedWith: StopCode? = StopCode.OTHER
        val phone = CameraChannel(pipe, share, { 0L }) { endedWith = it }
        share.request(params)
        share.onAnswer(true)
        phone.attach()
        phone.onMessage(CameraWire.started())
        assertTrue(capture.isOpen)
        phone.onMessage(CameraWire.started())
        assertTrue(pipe.closed)
        assertFalse(capture.isOpen)
        assertFalse(share.isCameraOn)
        assertEquals(CameraState.Stopped(StopReason.SESSION_ENDED), share.state)
        assertEquals(null, endedWith)
        assertEquals("0305", hex(pipe.sent.last()))
    }

    @Test
    fun `the computer refuses a frame before start`() {
        val r = CameraReader(max)
        assertEquals(FromPhone.Broken(CameraWireError.FRAME_BEFORE_START), r.read(byteArrayOf(0x04, 0, 0, 0, 1)))
        assertTrue(r.read(CameraWire.start(params)) is FromPhone.Start)
        assertEquals(FromPhone.Nothing, r.read(byteArrayOf(0x04, 0, 0, 0, 1)))
        r.reset()
        assertEquals(FromPhone.Broken(CameraWireError.FRAME_BEFORE_START), r.read(byteArrayOf(0x04, 0, 0, 0, 1)))
    }

    /** Kinds are frozen: an incompatible change is a new ability name (docs/architecture.md). */
    @Test
    fun `the kinds are exactly the frozen set`() {
        val known = setOf(1, 2, 3, 4, 5)
        for (b in 0..255) {
            val r = CameraReader(max)
            r.read(CameraWire.start(params))
            val unknown = r.read(byteArrayOf(b.toByte())) == FromPhone.Broken(CameraWireError.UNKNOWN_KIND)
            assertEquals(b !in known, unknown, "kind $b: kinds are frozen; a new format needs a new ability name")
            val fromPc = CameraWire.readFromComputer(byteArrayOf(b.toByte())) == FromComputer.Broken(CameraWireError.UNKNOWN_KIND)
            assertEquals(b !in known, fromPc, "kind $b")
        }
    }
}
