package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * [LiveCaptions]: off by default, sound handed to the recogniser only while on, the bounded audio queue, how lines
 * are shown and forgotten, and that `toString` never carries what was said.
 */
class LiveCaptionsTest {
    private class FakeBackend : SpeechBackend {
        var starts = 0
        var stops = 0
        override fun start(captions: LiveCaptions) { starts++ }
        override fun stop() { stops++ }
    }

    private class Screen : CaptionsDisplay {
        @Volatile var phase = Phase.OFF
        @Volatile var notice: Notice? = null
        @Volatile var lines: List<String> = emptyList()
        override fun show(phase: Phase, notice: Notice?, lines: List<String>) {
            this.phase = phase; this.notice = notice; this.lines = lines
        }
    }

    private var now = 0L
    private val backend = FakeBackend()
    private val screen = Screen()
    private fun captions(queue: Int = 16_000) =
        LiveCaptions(backend, screen, clock = { now }, clearAfterNanos = 8_000, queueSamples = queue)

    /** `frames` of 48 kHz mono at a fixed level. */
    private fun loud(frames: Int, level: Short = 8000): ByteBuffer {
        val b = ByteBuffer.allocate(frames * 2).order(ByteOrder.LITTLE_ENDIAN)
        repeat(frames) { b.putShort(level) }
        return b.flip()
    }

    @Test
    fun `off by default, and audio while off goes nowhere`() {
        val c = captions()
        assertEquals(Phase.OFF, c.phaseNow)
        c.onAudio(loud(4800), 16, 48_000, 1, 4800)
        c.onText("SECRETMARKER", final = true)
        assertNull(c.nextPcm(1000, 0))
        assertTrue(screen.lines.isEmpty())
        assertEquals(0, backend.starts)
        // Nothing from before the person turned captions on is ever handed over.
        c.turnOn(null)
        assertEquals(0, c.nextPcm(1000, 0)!!.size)
    }

    @Test
    fun `an unavailable phone never starts the recogniser`() {
        val c = captions()
        assertFalse(c.turnOn(Notice.NEEDS_NEWER_ANDROID))
        assertEquals(0, backend.starts)
        assertEquals(Phase.OFF, screen.phase)
        assertEquals(Notice.NEEDS_NEWER_ANDROID, screen.notice)
    }

    @Test
    fun `the received sound reaches the recogniser as 16 kHz mono pcm16`() {
        val c = captions()
        assertTrue(c.turnOn(null))
        assertEquals(1, backend.starts)
        c.onAudio(loud(4800), 16, 48_000, 1, 4800)
        val pcm = c.nextPcm(10_000, 0)!!
        assertEquals(1600 * 2, pcm.size)
        assertEquals(8000, ByteBuffer.wrap(pcm).order(ByteOrder.LITTLE_ENDIAN).getShort(0).toInt(), "level kept")
        assertEquals(0, c.nextPcm(10_000, 0)!!.size, "nothing left: an empty read on timeout")
    }

    @Test
    fun `no part of a sample from before turning off is averaged in after`() {
        val c = captions()
        c.turnOn(null)
        c.onAudio(loud(2), 16, 48_000, 1, 2) // two thirds of an output slot
        c.turnOff()
        c.turnOn(null)
        c.onAudio(loud(3, 0), 16, 48_000, 1, 3)
        val pcm = c.nextPcm(10, 0)!!
        assertEquals(2, pcm.size)
        assertEquals(0, ByteBuffer.wrap(pcm).order(ByteOrder.LITTLE_ENDIAN).getShort(0).toInt())
    }

    @Test
    fun `a huge guess is cut, not kept whole`() {
        val c = captions()
        c.turnOn(null)
        c.onText("word ".repeat(2_000_000), final = false)
        assertTrue(screen.lines.size <= 2)
        assertFalse(c.toString().contains("word"))
    }

    @Test
    fun `a slow recogniser drops the oldest audio and never grows`() {
        val c = captions(queue = 1600)
        c.turnOn(null)
        for (i in 0 until 10) c.onAudio(loud(4800, (1000 + i).toShort()), 16, 48_000, 1, 4800)
        val pcm = c.nextPcm(100_000, 0)!!
        assertEquals(1600 * 2, pcm.size)
        assertEquals(1009, ByteBuffer.wrap(pcm).order(ByteOrder.LITTLE_ENDIAN).getShort(0).toInt(), "newest kept")
        assertEquals(9L * 1600, c.dropped)
    }

    @Test
    fun `the writer thread is woken by audio and let go by turning off`() {
        val c = captions()
        c.turnOn(null)
        val got = CountDownLatch(1)
        val gone = CountDownLatch(1)
        val writer = Thread {
            while (true) {
                val pcm = c.nextPcm(1600, 5_000) ?: break
                if (pcm.isNotEmpty()) got.countDown()
            }
            gone.countDown()
        }.apply { start() }
        c.onAudio(loud(480), 16, 48_000, 1, 480)
        assertTrue(got.await(2, TimeUnit.SECONDS))
        c.turnOff()
        assertTrue(gone.await(2, TimeUnit.SECONDS), "writer let go well before its 5 s timeout")
        writer.join(1000)
        assertEquals(1, backend.stops)
    }

    @Test
    fun `guesses replace each other and final words stay, two clean lines at most`() {
        val c = captions()
        c.turnOn(null)
        c.onText("hello", final = false)
        assertEquals(listOf("hello"), screen.lines)
        assertEquals(Phase.ON, screen.phase)
        c.onText("hello there", final = false)
        assertEquals(listOf("hello there"), screen.lines)
        c.onText("Hello there.", final = true)
        c.onText("gen\u202Eeral\u200B", final = false)
        assertEquals(listOf("Hello there. general"), screen.lines)
        c.onText("general kenobi you are a bold one indeed my friend", final = true)
        c.onText("and the rest of this sentence goes on and on and on", final = false)
        assertTrue(screen.lines.size <= 2)
        assertTrue(screen.lines.all { it.codePointCount(0, it.length) <= 42 })
        assertTrue(screen.lines.joinToString(" ").endsWith("on and on and on"))
    }

    @Test
    fun `a repeated final sentence is shown once`() {
        val c = captions()
        c.turnOn(null)
        c.onText("thank you", final = true)
        c.onText("Thank you.", final = true)
        assertEquals(listOf("thank you"), screen.lines)
    }

    @Test
    fun `the band empties when nothing new is said`() {
        val c = captions()
        c.turnOn(null)
        c.onText("hello there", final = true)
        now += 7_999
        c.tick()
        assertEquals(listOf("hello there"), screen.lines)
        now += 1
        c.tick()
        assertTrue(screen.lines.isEmpty())
        assertEquals(Phase.ON, screen.phase, "captions stay on")
        // After the pause the same words may come again.
        c.onText("hello there", final = true)
        assertEquals(listOf("hello there"), screen.lines)
    }

    @Test
    fun `turning off forgets every word`() {
        val c = captions()
        c.turnOn(null)
        c.onText("hello there", final = true)
        c.turnOff()
        assertTrue(screen.lines.isEmpty())
        assertEquals(Phase.OFF, screen.phase)
        assertNull(screen.notice)
        c.turnOn(null)
        c.onText("hello there", final = true)
        assertEquals(listOf("hello there"), screen.lines, "a new session starts clean")
    }

    @Test
    fun `a recogniser problem turns captions off with a notice and clears the text`() {
        val c = captions()
        c.turnOn(null)
        c.onText("hello", final = true)
        c.onRecognizerGone(problem = false)
        assertEquals(Phase.ON, screen.phase, "the end of one listening session is not a problem")
        c.onRecognizerGone(problem = true)
        assertEquals(Phase.OFF, screen.phase)
        assertEquals(Notice.RECOGNITION_PROBLEM, screen.notice)
        assertTrue(screen.lines.isEmpty())
        assertEquals(1, backend.stops)
        assertNull(c.nextPcm(10, 0))
    }

    @Test
    fun `toString never carries what was said`() {
        val c = captions()
        c.turnOn(null)
        c.onText("SECRETMARKER words", final = true)
        assertFalse(c.toString().contains("SECRETMARKER"))
        val k = Committer().apply { commit("SECRETMARKER") }
        assertFalse(k.toString().contains("SECRETMARKER"))
    }
}
