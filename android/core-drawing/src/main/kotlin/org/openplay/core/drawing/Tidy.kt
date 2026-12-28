package org.openplay.core.drawing

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin

/**
 * What a finished stroke was recognised as, in the coordinates it was given in.
 * Ported from `Shape` in crates/apps/openplay-receiver/src/window/annotate/tidy.rs.
 */
sealed class Shape {
    /** A straight line from [from] to [to]. */
    data class Line(val from: Point, val to: Point) : Shape()

    /** Shaft from [from] to [tip], and the free ends of the two head wings. */
    data class Arrow(val from: Point, val tip: Point, val wings: List<Point>) : Shape()

    /** Axis-aligned: a box drawn at a slant is left as drawn. */
    data class Rectangle(val rect: Rect) : Shape()

    /** Axis-aligned ellipse filling [rect]; a circle when it is square. */
    data class Ellipse(val rect: Rect) : Shape()

    /** The shape as one polyline to paint, plus arrowhead wings if any. */
    fun outline(): Pair<List<Point>, List<Point>?> = when (this) {
        is Line -> listOf(from, to) to null
        is Arrow -> listOf(from, tip) to wings
        // Starts and ends mid-edge so the seam is not on a corner.
        is Rectangle -> {
            val top = Point(rect.center.x, rect.min.y)
            listOf(top, rect.rightTop, rect.rightBottom, rect.leftBottom, rect.leftTop, top) to null
        }
        is Ellipse -> {
            val c = rect.center
            val radii = rect.size / 2f
            val points = (0..Tidy.ELLIPSE_SEGMENTS).map { i ->
                val a = i.toFloat() / Tidy.ELLIPSE_SEGMENTS.toFloat() * TAU
                c + Point(radii.x * cos(a), radii.y * sin(a))
            }
            points to null
        }
    }
}

private val TAU: Float = (2.0 * PI).toFloat()

/**
 * Turns a finished hand-drawn stroke into the clean shape it was meant to be:
 * a straight line, an arrow, a rectangle or an ellipse; anything else is left
 * exactly as drawn. Plain geometry in screen pixels, no model, nothing stored.
 * A line-for-line port of tidy.rs; see that file for the method and sources.
 */
object Tidy {
    const val SAMPLES = 64
    const val MIN_SIZE = 24f
    const val LINE_TOL = 0.07f
    const val LINE_MAX_DETOUR = 1.2f
    const val HEAD_MIN = 0.1f
    const val HEAD_MAX = 1.0f
    const val HEAD_SPREAD = 0.05f
    const val HEAD_REACH = 0.5f
    const val WING_MIN = 0.08f
    const val WING_MAX = 0.3f
    const val WING_ANGLE = 0.5f
    const val CLOSE_TOL = 0.2f
    const val MIN_ASPECT = 0.1f
    const val RECT_TOL = 0.12f
    const val ELLIPSE_MEAN_TOL = 0.1f
    const val ELLIPSE_MAX_TOL = 0.25f
    const val ELLIPSE_SEGMENTS = 64

    /** Recognises a finished stroke, or `null` to keep it as drawn. */
    fun recognise(points: List<Point>): Shape? {
        if (points.size < 2 || pathLength(points) < MIN_SIZE) return null
        val pts = resample(points, SAMPLES)
        val start = pts.first()
        val end = pts.last()

        if (isLine(pts)) return Shape.Line(start, end)
        arrow(pts)?.let { return it }

        val bbox = Rect.fromPoints(pts)
        val w = bbox.width
        val h = bbox.height
        val closed = (end - start).length() <= CLOSE_TOL * bbox.size.length()
        if (!closed || maxOf(w, h) < MIN_SIZE || minOf(w, h) < MIN_ASPECT * maxOf(w, h)) return null
        if (isRectangle(pts, bbox)) return Shape.Rectangle(bbox)
        if (isEllipse(pts, bbox)) return Shape.Ellipse(bbox)
        return null
    }

    /** Straight: close to the start-end segment, and without doubling back. */
    private fun isLine(pts: List<Point>): Boolean {
        val start = pts.first()
        val end = pts.last()
        val chord = (end - start).length()
        return chord >= MIN_SIZE &&
            pathLength(pts) <= LINE_MAX_DETOUR * chord &&
            pts.all { distanceToLine(it, start, end) <= LINE_TOL * chord }
    }

    /** A straight shaft to the point furthest from the start, then a short head. */
    private fun arrow(pts: List<Point>): Shape? {
        val from = pts[0]
        // Rust's `max_by` keeps the last of equal maxima.
        var tipAt = 0
        for (i in pts.indices) {
            if ((pts[i] - from).length() >= (pts[tipAt] - from).length()) tipAt = i
        }
        val shaft = pts.subList(0, tipAt + 1)
        val head = pts.subList(tipAt, pts.size)
        val tip = pts[tipAt]
        val length = (tip - from).length()
        if (head.size < 2 || !isLine(shaft)) return null
        val headLength = pathLength(head)
        val spread = head.fold(0f) { m, p -> maxOf(m, distanceToLine(p, from, tip)) }
        val reach = head.fold(0f) { m, p -> maxOf(m, (p - tip).length()) }
        if (headLength < HEAD_MIN * length || headLength > HEAD_MAX * length ||
            spread < HEAD_SPREAD * length ||
            reach > HEAD_REACH * length
        ) {
            return null
        }
        val back = (from - tip) / length
        val wing = reach.coerceIn(WING_MIN * length, WING_MAX * length)
        val wings = listOf(
            tip + rotate(back, WING_ANGLE) * wing,
            tip + rotate(back, -WING_ANGLE) * wing,
        )
        return Shape.Arrow(from, tip, wings)
    }

    /** Every point hugs an edge of the bounding box, and every corner is visited. */
    internal fun isRectangle(pts: List<Point>, bbox: Rect): Boolean {
        val tol = RECT_TOL * minOf(bbox.width, bbox.height)
        val nearEdge = pts.all { p ->
            val d = minOf(
                minOf(abs(p.x - bbox.min.x), abs(p.x - bbox.max.x)),
                minOf(abs(p.y - bbox.min.y), abs(p.y - bbox.max.y)),
            )
            d <= tol
        }
        val corners = listOf(bbox.leftTop, bbox.rightTop, bbox.rightBottom, bbox.leftBottom)
        return nearEdge && corners.all { c -> pts.any { (it - c).length() <= tol } }
    }

    /** Every point near the ellipse inscribed in the bounding box. */
    internal fun isEllipse(pts: List<Point>, bbox: Rect): Boolean {
        val c = bbox.center
        val radii = bbox.size / 2f
        val errors = pts.map { abs((it - c).div(radii).length() - 1f) }
        var sum = 0f
        for (e in errors) sum += e
        val mean = sum / errors.size.toFloat()
        return mean <= ELLIPSE_MEAN_TOL && errors.all { it <= ELLIPSE_MAX_TOL }
    }

    /** $1 step 1: `n` points evenly spaced along the path. */
    internal fun resample(points: List<Point>, n: Int): List<Point> {
        val interval = pathLength(points) / (n - 1).toFloat()
        val out = ArrayList<Point>(n)
        out.add(points[0])
        var prev = points[0]
        var acc = 0f
        for (k in 1 until points.size) {
            val next = points[k]
            var seg = (next - prev).length()
            while (acc + seg >= interval && out.size < n) {
                val q = prev + (next - prev) * ((interval - acc) / seg)
                out.add(q)
                prev = q
                seg = (next - prev).length()
                acc = 0f
            }
            acc += seg
            prev = next
        }
        // Rounding can leave the last point out.
        while (out.size < n) out.add(points.last())
        return out
    }

    internal fun pathLength(points: List<Point>): Float {
        var sum = 0f
        for (i in 1 until points.size) sum += (points[i] - points[i - 1]).length()
        return sum
    }

    /** Distance from `p` to the infinite line through `a` and `b`. */
    private fun distanceToLine(p: Point, a: Point, b: Point): Float {
        val ab = b - a
        val len = ab.length()
        if (len == 0f) return (p - a).length()
        return abs(ab.x * (p.y - a.y) - ab.y * (p.x - a.x)) / len
    }

    private fun rotate(v: Point, angle: Float): Point {
        val s = sin(angle)
        val c = cos(angle)
        return Point(v.x * c - v.y * s, v.x * s + v.y * c)
    }
}
