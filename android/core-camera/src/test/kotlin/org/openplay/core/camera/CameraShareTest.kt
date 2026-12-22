package org.openplay.core.camera

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.RememberedDevices

/**
 * The phone's end ([CameraShare]) on its own, and fed into the computer's rules
 * ([CameraLink]) in one JVM. Also the Rust unit tests of `camera_link/` that the
 * fixtures do not cover (Debug hiding bytes and names, the indicator following
 * an open device).
 */
class CameraShareTest {
    private class FakeCapture(var opensOk: Boolean = true) : CameraCapture {
        override var isOpen = false
        var opens = 0
        var closes = 0

        override fun open(params: StreamParams): Boolean {
            if (!opensOk) return false
            isOpen = true
            opens += 1
            return true
        }

        override fun close() {
            if (isOpen) closes += 1
            isOpen = false
        }
    }

    private val params = StreamParams.of("h264", 1280, 720, 30, 4000)

    private fun frame(n: Int = 5) = Frame(ByteArray(n) { 0x65 })

    private fun streaming(capture: FakeCapture = FakeCapture()): Pair<CameraShare, FakeCapture> {
        val s = CameraShare(capture)
        assertTrue(s.request(params))
        assertTrue(s.onAnswer(true))
        assertTrue(s.start(0))
        return s to capture
    }

    @Test
    fun `the camera never opens before the computer's Allow`() {
        val cap = FakeCapture()
        val s = CameraShare(cap)
        assertFalse(s.start(0))
        assertEquals(ShareFrameResult.NOT_STREAMING, s.onEncodedFrame(frame(), 0))
        assertTrue(s.request(params))
        assertEquals(CameraState.Asked, s.state)
        assertFalse(s.start(0))
        assertEquals(ShareFrameResult.NOT_STREAMING, s.onEncodedFrame(frame(), 1))
        // Waiting forever is not a yes.
        assertFalse(s.tick(Long.MAX_VALUE))
        assertEquals(CameraState.Asked, s.state)
        assertEquals(0, cap.opens)
        assertFalse(s.isCameraOn)
        assertNull(s.nextFrame())
    }

    @Test
    fun `deny ends it without opening the camera`() {
        val cap = FakeCapture()
        val s = CameraShare(cap)
        s.request(params)
        assertTrue(s.onAnswer(false))
        assertEquals(CameraState.Stopped(StopReason.DENIED), s.state)
        assertFalse(s.start(0))
        assertFalse(s.onAnswer(true), "a late yes after a no changes nothing")
        assertEquals(0, cap.opens)
    }

    @Test
    fun `one share at a time`() {
        val (s, _) = streaming()
        assertFalse(s.request(params))
        assertEquals(CameraState.Streaming, s.state)
        assertFalse(s.onAnswer(false), "an answer while streaming is not for us")
        assertEquals(CameraState.Streaming, s.state)
    }

    @Test
    fun `frames the computer would refuse are never queued`() {
        val (s, _) = streaming()
        assertEquals(ShareFrameResult.EMPTY, s.onEncodedFrame(frame(0), 1))
        assertEquals(ShareFrameResult.TOO_LARGE, s.onEncodedFrame(frame(WatchdogConfig().maxFrameBytes + 1), 2))
        assertEquals(ShareFrameResult.QUEUED, s.onEncodedFrame(frame(), 3))
        assertEquals(1, s.queue.size)
        val w = s.watchdog!!
        assertEquals(1, w.refusedEmpty)
        assertEquals(1, w.refusedLarge)
    }

    @Test
    fun `a run of bad frames ends the share and closes the camera`() {
        val (s, cap) = streaming()
        repeat(29) { assertEquals(ShareFrameResult.EMPTY, s.onEncodedFrame(frame(0), 1)) }
        assertEquals(ShareFrameResult.ENDED, s.onEncodedFrame(frame(0), 1))
        assertEquals(CameraState.Stopped(StopReason.MISBEHAVING), s.state)
        assertFalse(cap.isOpen)
        assertFalse(s.isCameraOn)
    }

    @Test
    fun `an encoder running fast loses frames but keeps the share`() {
        val (s, cap) = streaming()
        repeat(60) { assertEquals(ShareFrameResult.QUEUED, s.onEncodedFrame(frame(), 10)) }
        repeat(200) { assertEquals(ShareFrameResult.TOO_FAST, s.onEncodedFrame(frame(), 20)) }
        assertEquals(CameraState.Streaming, s.state)
        assertTrue(cap.isOpen)
        assertEquals(200, s.droppedTooFast)
        // Over-sized and empty frames do not use the window, as on the computer.
        assertEquals(ShareFrameResult.EMPTY, s.onEncodedFrame(frame(0), 30))
        assertEquals(ShareFrameResult.QUEUED, s.onEncodedFrame(frame(), 1_010))
    }

    @Test
    fun `a slow network drops the oldest frames`() {
        val (s, _) = streaming()
        repeat(QUEUE_FRAMES + 3) { i -> s.onEncodedFrame(Frame(byteArrayOf(i.toByte())), i * 100L) }
        assertEquals(QUEUE_FRAMES, s.queue.size)
        assertEquals(3, s.queue.counters.droppedOldest)
        assertEquals(3, s.nextFrame()!!.bytes()[0].toInt())
    }

    @Test
    fun `a quiet camera ends the share at the computer's stall limit`() {
        val (s, cap) = streaming()
        s.onEncodedFrame(frame(), 1_000)
        assertFalse(s.tick(3_999))
        assertTrue(s.tick(4_000))
        assertEquals(CameraState.Stopped(StopReason.STALLED), s.state)
        assertFalse(cap.isOpen)
    }

    @Test
    fun `every way out closes the camera and drops queued frames`() {
        val ends = listOf<Pair<StopReason, (CameraShare) -> Boolean>>(
            StopReason.STOPPED to { it.stop() },
            StopReason.STOPPED to { it.onRemoteStop() },
            StopReason.REVOKED to { it.onRevoked() },
            StopReason.SESSION_ENDED to { it.onSessionEnded() },
            StopReason.DEVICE_FAILED to { it.onCaptureFailed() },
        )
        for ((reason, end) in ends) {
            val (s, cap) = streaming()
            s.onEncodedFrame(frame(), 1)
            assertTrue(end(s), "$reason")
            assertEquals(CameraState.Stopped(reason), s.state)
            assertFalse(cap.isOpen, "$reason")
            assertEquals(1, cap.closes, "$reason")
            assertNull(s.nextFrame(), "$reason")
            assertEquals(ShareFrameResult.NOT_STREAMING, s.onEncodedFrame(frame(), 2), "$reason")
            assertFalse(end(s), "$reason: a second end does nothing")
            // A fresh share needs a fresh Allow.
            assertTrue(s.request(params))
            assertEquals(CameraState.Asked, s.state)
        }
    }

    @Test
    fun `a camera that will not open ends the share`() {
        val cap = FakeCapture(opensOk = false)
        val s = CameraShare(cap)
        s.request(params)
        s.onAnswer(true)
        assertFalse(s.start(0))
        assertEquals(CameraState.Stopped(StopReason.DEVICE_FAILED), s.state)
        assertFalse(s.isCameraOn)
    }

    @Test
    fun `the indicator shows whenever the camera is open, whatever the state says`() {
        val cap = FakeCapture()
        val s = CameraShare(cap)
        cap.open(params)
        assertTrue(s.isCameraOn)
        // Stop closes a camera left open by mistake, even with no share.
        assertFalse(s.stop())
        assertFalse(cap.isOpen)
        assertFalse(s.isCameraOn)
    }

    @Test
    fun `nothing printed holds frame bytes or names`() {
        val (s, _) = streaming()
        s.onEncodedFrame(Frame("PIXELDATA".toByteArray()), 1)
        assertEquals("Frame { .. }", Frame("SECRETPIXELS".toByteArray()).toString())
        assertFalse(s.toString().contains("PIXEL"))
        assertFalse(s.queue.toString().contains("PIXEL"))

        val ab = Abilities(RememberedDevices { false })
        val link = CameraLink(LoopbackSink())
        val id = (link.ask(ab, "phone-a", "Phone A") as AskResult.Asked).prompt
        link.decide(ab, id, true)
        link.start(ab, "phone-a", params, 0)
        link.onFrame(ab, "phone-a", Frame("PIXELDATA".toByteArray()), 1)
        val text = link.toString()
        assertFalse(text.contains("PIXEL") || text.contains("Phone A") || text.contains("phone-a"), text)
    }

    @Test
    fun `parameters the computer refuses cannot be announced`() {
        assertEquals(ParamError.ODD, assertThrows(ParamException::class.java) { StreamParams.of("h264", 1281, 720, 30, 4000) }.error)
        assertEquals(ParamError.CODEC, StreamParams.check("h265", 1280, 720, 30, 4000))
        assertEquals(ParamError.WIDTH, StreamParams.check("h264", -2, 720, 30, 4000))
        assertEquals(ParamError.CODEC, StreamParams.check("h26\uFF14", 1280, 720, 30, 4000))
    }

    /** The computer's virtual camera, in memory. */
    private class LoopbackSink : CameraSink {
        override var isOpen = false
        var written = 0

        override fun refusal(): DeviceError? = null

        override fun open(params: StreamParams): DeviceError? {
            isOpen = true
            return null
        }

        override fun write(frame: ByteArray): DeviceError? {
            written += 1
            return null
        }

        override fun close() {
            isOpen = false
        }
    }

    @Test
    fun `the computer accepts everything the phone sends, and both end together`() {
        val ab = Abilities(RememberedDevices { false })
        val sink = LoopbackSink()
        val pc = CameraLink(sink)
        val cap = FakeCapture()
        val phone = CameraShare(cap)
        val dev = "phone-a"

        assertTrue(phone.request(params))
        val id = (pc.ask(ab, dev, "Phone A") as AskResult.Asked).prompt
        assertEquals(DecideResult.ALLOWED, pc.decide(ab, id, true))
        assertTrue(phone.onAnswer(true))
        assertEquals(StartResult.Started, pc.start(ab, "phone-a", params, 0))
        assertTrue(phone.start(0))

        // An encoder gone wild: bursts far over the rate, empty and huge frames,
        // all at once. The phone filters; the computer must refuse nothing.
        var sent = 0
        for (t in 0L until 5_000L step 5) {
            val size = when ((t / 5) % 50) {
                7L -> 0
                13L -> WatchdogConfig().maxFrameBytes + 1
                else -> 1_000
            }
            phone.onEncodedFrame(Frame(ByteArray(size)), t)
            while (true) {
                val f = phone.nextFrame() ?: break
                assertEquals(FrameResult.Accepted, pc.onFrame(ab, dev, f, t), "frame at $t")
                sent += 1
            }
            pc.pump(ab)
            assertFalse(pc.tick(ab, t))
            assertFalse(phone.tick(t))
        }
        assertTrue(sent > 0)
        assertEquals(sent, sink.written)
        assertEquals(0L, pc.watchdog!!.refusedEmpty + pc.watchdog!!.refusedLarge + pc.watchdog!!.refusedFast)
        assertTrue(phone.droppedTooFast > 0, "the burst was really over the rate")
        assertEquals(0L, phone.watchdog!!.refusedFast)
        assertTrue(phone.isCameraOn && pc.isCameraOn)

        // Stop on the computer: both sides end and close.
        assertTrue(pc.stop(ab, dev))
        assertTrue(phone.onRemoteStop())
        assertFalse(phone.isCameraOn || pc.isCameraOn)
        assertFalse(cap.isOpen || sink.isOpen)
    }
}
