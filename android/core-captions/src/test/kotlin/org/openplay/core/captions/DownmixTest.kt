package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * [Downmix]: 16 kHz mono from other rates and channel counts, the same output however the input is cut, malformed
 * calls refused and counted, and [toPcm16Le].
 */
class DownmixTest {
    /** Interleaved 16-bit little-endian PCM; `value(frame, channel)` in [-1, 1]. */
    private fun pcm(frames: Int, channels: Int, value: (Int, Int) -> Double): ByteBuffer {
        val b = ByteBuffer.allocate(frames * channels * 2).order(ByteOrder.LITTLE_ENDIAN)
        for (f in 0 until frames) for (c in 0 until channels) b.putShort((value(f, c) * 32767).roundToInt().toShort())
        return b.flip()
    }

    private fun crossings(x: FloatArray) = (1 until x.size).count { (x[it - 1] < 0) != (x[it] < 0) }

    @Test
    fun `48 kHz stereo becomes 16 kHz mono with the pitch kept`() {
        val frames = 48_000
        val tone = pcm(frames, 2) { f, _ -> 0.5 * sin(2 * PI * 440 * f / 48_000.0) }
        val out = Downmix().convert(tone, 16, 48_000, 2, frames)
        assertEquals(16_000, out.size)
        // 440 Hz for one second crosses zero about 880 times.
        assertTrue(abs(crossings(out) - 880) <= 2, "crossings ${crossings(out)}")
        assertTrue(out.all { abs(it) <= 0.51f })
    }

    @Test
    fun `channels are averaged`() {
        val out = Downmix().convert(pcm(48, 2) { _, c -> if (c == 0) 0.5 else -0.25 }, 16, 48_000, 2, 48)
        assertEquals(16, out.size)
        assertTrue(out.all { abs(it - 0.125f) < 1e-3 }, out.joinToString())
    }

    @Test
    fun `a high tone mostly cancels instead of folding back`() {
        // 16 kHz at 48 kHz in: the box filter over 3 samples cancels it exactly.
        val out = Downmix().convert(pcm(4800, 1) { f, _ -> 0.5 * sin(2 * PI * 16_000 * f / 48_000.0) }, 16, 48_000, 1, 4800)
        assertTrue(out.all { abs(it) < 0.01f }, "max ${out.maxOf { abs(it) }}")
    }

    @Test
    fun `the output does not depend on how the input is cut`() {
        val frames = 44_100
        val all = pcm(frames, 1) { f, _ -> sin(f * 0.01) * 0.3 }
        val whole = Downmix().convert(all.duplicate(), 16, 44_100, 1, frames)
        val d = Downmix()
        val parts = mutableListOf<Float>()
        var at = 0
        for (n in generateSequence(1) { it * 3 % 997 + 1 }) {
            if (at >= frames) break
            val k = minOf(n, frames - at)
            val slice = all.duplicate().position(at * 2).limit((at + k) * 2).slice()
            parts.addAll(d.convert(slice, 16, 44_100, 1, k).toList())
            at += k
        }
        assertArrayEquals(whole, parts.toFloatArray())
        assertEquals(16_000, whole.size)
    }

    @Test
    fun `8 kHz is held up to 16 kHz`() {
        val out = Downmix().convert(pcm(80, 1) { f, _ -> f / 100.0 }, 16, 8_000, 1, 80)
        assertEquals(160, out.size)
        assertEquals(out[0], out[1])
        assertEquals(out[2], out[3])
    }

    @Test
    fun `the caller's buffer position is not moved`() {
        val b = pcm(48, 1) { _, _ -> 0.1 }
        Downmix().convert(b, 16, 48_000, 1, 48)
        assertEquals(0, b.position())
    }

    @Test
    fun `malformed calls give nothing and are counted, never thrown`() {
        val d = Downmix()
        val ok = pcm(48, 1) { _, _ -> 0.1 }
        assertEquals(0, d.convert(ok.duplicate(), 8, 48_000, 1, 48).size)
        assertEquals(0, d.convert(ok.duplicate(), 16, 1_000, 1, 48).size)
        assertEquals(0, d.convert(ok.duplicate(), 16, 48_000, 0, 48).size)
        assertEquals(0, d.convert(ok.duplicate(), 16, 48_000, 9, 1).size)
        assertEquals(0, d.convert(ok.duplicate(), 16, 48_000, 1, 49).size) // more frames than bytes
        assertEquals(0, d.convert(ok.duplicate(), 16, 48_000, 1, -1).size)
        assertEquals(0, d.convert(ok.duplicate(), 16, 48_000, 2, Int.MAX_VALUE).size)
        assertEquals(7, d.refused)
        assertEquals(16, d.convert(ok.duplicate(), 16, 48_000, 1, 48).size)
    }

    @Test
    fun `pcm16 is little-endian and clamped`() {
        val b = toPcm16Le(floatArrayOf(0f, 0.5f, -1f, 2f, -2f))
        val s = ByteBuffer.wrap(b).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        assertEquals(listOf<Short>(0, 16384, -32768, 32767, -32768), List(5) { s.get(it) })
    }
}
