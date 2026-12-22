package org.openplay.core.drawing

import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin

/** Synthetic hand-drawn strokes, ported from `tidy::samples` (tidy.rs). */
internal class Wobble {
    private var state: UInt = 0x9E3779B9u

    /** xorshift32, in -1..1. */
    fun next(): Float {
        state = state xor (state shl 13)
        state = state xor (state shr 17)
        state = state xor (state shl 5)
        return (state.toFloat() / UInt.MAX_VALUE.toFloat()) * 2f - 1f
    }
}

internal fun p(x: Float, y: Float) = Point(x, y)

internal fun rect(x: Float, y: Float, w: Float, h: Float) = Rect.fromMinSize(x, y, w, h)

/** A circle drawn by hand: radius off by up to 5%, overshooting the start. */
internal fun noisyCircle(c: Point, r: Float): List<Point> {
    val w = Wobble()
    val tau = (2.0 * PI).toFloat()
    return (0 until 90).map { i ->
        val a = 0.7f + i.toFloat() / 84f * tau
        val rr = r * (1f + 0.05f * w.next())
        Point(c.x + rr * cos(a), c.y + rr * sin(a))
    }
}

/** Straight segments from corner to corner, each point jittered. */
internal fun jitteredPath(corners: List<Point>, perSide: Int, jitter: Float): List<Point> {
    val w = Wobble()
    val out = ArrayList<Point>()
    for (k in 0 until corners.size - 1) {
        val a = corners[k]
        val b = corners[k + 1]
        for (i in 0 until perSide) {
            val t = i.toFloat() / perSide.toFloat()
            val q = a + (b - a) * t
            out.add(Point(q.x + jitter * w.next(), q.y + jitter * w.next()))
        }
    }
    out.add(corners.last())
    return out
}
