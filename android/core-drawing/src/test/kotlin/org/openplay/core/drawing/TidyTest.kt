package org.openplay.core.drawing

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import kotlin.math.abs
import kotlin.math.sin

/** The tests of `tidy.rs`, ported. */
class TidyTest {
    @Test
    fun `a noisy circle becomes an ellipse around it`() {
        val r = (Tidy.recognise(noisyCircle(p(300f, 200f), 100f)) as Shape.Ellipse).rect
        assertTrue((r.center - p(300f, 200f)).length() < 8f, "$r")
        assertTrue(abs(r.width - 200f) < 15f, "$r")
        assertTrue(abs(r.height - 200f) < 15f, "$r")
    }

    @Test
    fun `a hand drawn box becomes a rectangle`() {
        val stroke = jitteredPath(
            listOf(p(250f, 102f), p(398f, 98f), p(403f, 301f), p(101f, 297f), p(97f, 103f), p(270f, 100f)),
            20,
            3f,
        )
        val r = (Tidy.recognise(stroke) as Shape.Rectangle).rect
        assertTrue((r.min - p(100f, 100f)).length() < 10f, "$r")
        assertTrue((r.max - p(400f, 300f)).length() < 10f, "$r")
    }

    @Test
    fun `a wobbly line becomes straight between its ends`() {
        val stroke = (0..60).map { i ->
            val t = i / 60f
            p(50f + 400f * t, 50f + 200f * t + 6f * sin(t * 17f))
        }
        val line = Tidy.recognise(stroke) as Shape.Line
        assertTrue((line.from - stroke[0]).length() < 1f)
        assertTrue((line.to - stroke[60]).length() < 1f)
    }

    @Test
    fun `a line with a head becomes an arrow`() {
        val stroke = jitteredPath(
            listOf(p(50f, 300f), p(400f, 300f), p(355f, 272f), p(400f, 300f), p(355f, 328f)),
            25,
            2f,
        )
        val a = Tidy.recognise(stroke) as Shape.Arrow
        assertTrue((a.from - p(50f, 300f)).length() < 5f)
        assertTrue((a.tip - p(400f, 300f)).length() < 8f)
        assertTrue(a.wings[0].x < a.tip.x && a.wings[1].x < a.tip.x)
        assertTrue((a.wings[0].y - 300f) * (a.wings[1].y - 300f) < 0f, "${a.wings}")
    }

    @Test
    fun `scribbles ticks and small marks are left as drawn`() {
        val w = Wobble()
        val scribble = (0 until 80).map { p(200f + 100f * w.next(), 200f + 100f * w.next()) }
        assertNull(Tidy.recognise(scribble))
        assertNull(Tidy.recognise(jitteredPath(listOf(p(100f, 200f), p(150f, 260f), p(300f, 60f)), 20, 1f)))
        assertNull(Tidy.recognise(jitteredPath(listOf(p(100f, 100f), p(100f, 300f), p(220f, 300f)), 20, 1f)))
        // An open arc (a "C") is not closed, so not a circle.
        assertNull(Tidy.recognise(noisyCircle(p(300f, 200f), 100f).subList(0, 50)))
        assertNull(Tidy.recognise(listOf(p(10f, 10f), p(15f, 12f))))
        assertNull(Tidy.recognise(listOf(p(10f, 10f))))
        assertNull(Tidy.recognise(emptyList()))
    }

    @Test
    fun `a circle is not a rectangle and a box is not an ellipse`() {
        val circle = Tidy.resample(noisyCircle(p(300f, 200f), 100f), Tidy.SAMPLES)
        assertFalse(Tidy.isRectangle(circle, Rect.fromPoints(circle)))
        val square = Tidy.resample(
            jitteredPath(listOf(p(100f, 100f), p(300f, 100f), p(300f, 300f), p(100f, 300f), p(100f, 100f)), 20, 0f),
            Tidy.SAMPLES,
        )
        assertFalse(Tidy.isEllipse(square, Rect.fromPoints(square)))
    }

    @Test
    fun `resampling gives evenly spaced points from end to end`() {
        val pts = Tidy.resample(listOf(p(0f, 0f), p(10f, 0f), p(100f, 0f)), 11)
        assertEquals(11, pts.size)
        pts.forEachIndexed { i, pt -> assertTrue(abs(pt.x - i * 10f) < 1e-3f, "$pts") }
    }
}
