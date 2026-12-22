package org.openplay.core.drawing

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.sign
import kotlin.math.truncate

/**
 * A point or a vector in screen units, in `Float` like egui's `Pos2`/`Vec2`,
 * so that the arithmetic is the same single-precision arithmetic as Rust's.
 */
data class Point(val x: Float, val y: Float) {
    operator fun plus(o: Point) = Point(x + o.x, y + o.y)

    operator fun minus(o: Point) = Point(x - o.x, y - o.y)

    operator fun times(f: Float) = Point(x * f, y * f)

    operator fun div(f: Float) = Point(x / f, y / f)

    /** Component by component, as egui's `Vec2 * Vec2`. */
    fun times(o: Point) = Point(x * o.x, y * o.y)

    /** Component by component, as egui's `Vec2 / Vec2`. */
    fun div(o: Point) = Point(x / o.x, y / o.y)

    /** egui's `Vec2::length`: `x.hypot(y)`. */
    fun length(): Float = hypot(x, y)
}

/** An axis-aligned rectangle, as egui's `Rect`: `min` and `max` corners. */
data class Rect(val min: Point, val max: Point) {
    val width: Float get() = max.x - min.x
    val height: Float get() = max.y - min.y
    val size: Point get() = max - min
    val center: Point get() = Point((min.x + max.x) / 2f, (min.y + max.y) / 2f)
    val leftTop: Point get() = min
    val rightTop: Point get() = Point(max.x, min.y)
    val rightBottom: Point get() = max
    val leftBottom: Point get() = Point(min.x, max.y)

    companion object {
        /** egui's `Rect::from_min_size`: `max` is `min + size`, rounded as Rust rounds it. */
        fun fromMinSize(x: Float, y: Float, width: Float, height: Float) =
            Rect(Point(x, y), Point(x + width, y + height))

        /** egui's `Rect::from_points`: the smallest box around them. */
        fun fromPoints(points: List<Point>): Rect {
            var minX = Float.POSITIVE_INFINITY
            var minY = Float.POSITIVE_INFINITY
            var maxX = Float.NEGATIVE_INFINITY
            var maxY = Float.NEGATIVE_INFINITY
            for (p in points) {
                minX = minOf(minX, p.x)
                minY = minOf(minY, p.y)
                maxX = maxOf(maxX, p.x)
                maxY = maxOf(maxY, p.y)
            }
            return Rect(Point(minX, minY), Point(maxX, maxY))
        }
    }
}

/** Rust's `f32::round`: halves go away from zero (Kotlin's `round` goes to even). */
internal fun roundHalfAway(v: Float): Float {
    val t = truncate(v)
    return if (abs(v - t) >= 0.5f) t + sign(v) else t
}
