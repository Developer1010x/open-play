package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Sound moves to the pipe without ever blocking; a recogniser that reads nothing or is gone is noticed. */
class AudioPumpTest {
    private class Silent : SpeechBackend {
        override fun start(captions: LiveCaptions) {}
        override fun stop() {}
    }

    private val captions = LiveCaptions(Silent(), { _, _, _ -> }).also { it.turnOn(null) }
    private var now = 0L

    private fun feed(frames: Int) {
        val b = ByteBuffer.allocate(frames * 2).order(ByteOrder.LITTLE_ENDIAN)
        captions.onAudio(b, 16, 16_000, 1, frames)
    }

    private inner class Pipe(var ready: Boolean = true, var broken: Boolean = false) : PcmPipe {
        val written = mutableListOf<Int>()
        var closed = false
        override fun writable(timeoutMs: Int): Boolean {
            now += timeoutMs
            return ready
        }
        override fun write(bytes: ByteArray) {
            if (broken) throw IOException("gone")
            written += bytes.size
        }
        override fun close() { closed = true }
    }

    private fun pump(pipe: Pipe, stopped: () -> Boolean) =
        pumpAudio(captions, pipe, stopped, stallMs = 1_000, clockMs = { now }, waitMs = 1)

    @Test
    fun `queued sound goes out in pieces a pipe takes without blocking`() {
        feed(5_000)
        val pipe = Pipe()
        var rounds = 0
        assertEquals(PumpEnd.STOPPED, pump(pipe) { ++rounds > 10 })
        assertEquals(10_000, pipe.written.sum())
        assertTrue(pipe.written.all { it <= PcmPipe.CHUNK_BYTES })
        assertTrue(pipe.closed)
    }

    @Test
    fun `a pipe nobody reads is given up, and nothing is written into it`() {
        feed(5_000)
        val pipe = Pipe(ready = false)
        assertEquals(PumpEnd.STALLED, pump(pipe) { false })
        assertTrue(pipe.written.isEmpty())
        assertTrue(pipe.closed)
    }

    @Test
    fun `only clearly more than the pipe holds counts as fed`() {
        val pipe = FedPipe(Pipe(), capacity = 8_192)
        val chunk = ByteArray(PcmPipe.CHUNK_BYTES)
        // Two chunks fill a pipe nobody reads, and a third is within the doubt.
        repeat(3) {
            pipe.write(chunk)
            assertFalse(pipe.fed, "after ${it + 1}")
        }
        pipe.write(chunk)
        assertTrue(pipe.fed)
    }

    @Test
    fun `a broken pipe ends the pump`() {
        feed(100)
        val pipe = Pipe(broken = true)
        assertEquals(PumpEnd.BROKEN, pump(pipe) { false })
        assertTrue(pipe.closed)
    }

    @Test
    fun `captions turned off end the pump`() {
        captions.turnOff()
        val pipe = Pipe()
        assertEquals(PumpEnd.STOPPED, pump(pipe) { false })
        assertTrue(pipe.closed)
    }
}
