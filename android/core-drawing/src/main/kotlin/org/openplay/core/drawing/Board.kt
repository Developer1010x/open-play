package org.openplay.core.drawing

/** A pen to choose from: its name on the button, and its colour as 0xRRGGBB. */
data class Pen(val name: String, val rgb: Int)

/**
 * One finished or growing line, as a copy for painting: [points] (and the
 * arrowhead [head], two wing ends joined to the last point) are 0..1 across the
 * picture it was drawn on.
 */
data class Stroke(val rgb: Int, val points: List<Point>, val head: List<Point>?)

/** What to paint for one stroke on screen; see [Board.ink]. */
sealed class Ink {
    abstract val rgb: Int

    /** A stroke of one point: a filled dot. */
    data class Dot(override val rgb: Int, val center: Point, val radius: Float) : Ink()

    /** A polyline [width] wide, and the arrowhead `[left, tip, right]` if any. */
    data class Line(
        override val rgb: Int,
        val points: List<Point>,
        val head: List<Point>?,
        val width: Float,
    ) : Ink()
}

/**
 * What the person at the board controls: which sender is shown large, and the
 * lines drawn over the video. Ported from `Board` in
 * crates/apps/openplay-receiver/src/window/annotate.rs, checked against
 * fixtures/drawing/board.json.
 *
 * All of it stays on this screen. Nothing is sent to a sender and nothing is
 * saved: strokes live in memory and go when they are cleared or when the sender
 * they were drawn on leaves. `K` identifies a sender's tile (a connection).
 * Not thread-safe: call it from the UI thread only.
 */
class Board<K : Any> {
    /** Sender shown large, the others in a strip. */
    var spotlight: K? = null

    /** Touch draws instead of pressing tiles. Change it with [setDrawing]. */
    var drawing: Boolean = false
        private set

    /** Index into [PENS]. One past the end draws with the last pen, as in Rust. */
    var pen: Int = 0
        set(value) {
            require(value >= 0) { "pen index must not be negative" }
            field = value
        }

    /**
     * A finished stroke that looks like a line, arrow, box or ellipse is
     * replaced by the clean shape. On by default; a wrong snap is one Undo away.
     */
    var tidy: Boolean = true

    private class Growing(val rgb: Int, var points: MutableList<Point>, var head: List<Point>?)

    private val strokes = HashMap<K, MutableList<Growing>>()

    /** Which tile each stroke went to, oldest first, so undo removes the last one anywhere. */
    private val history = ArrayList<K>()

    /** Tile whose last stroke is still being drawn. */
    var active: K? = null
        private set

    /** Forgets the strokes and spotlight of senders which left. */
    fun retain(tiles: Collection<K>) {
        strokes.keys.retainAll { it in tiles }
        history.retainAll { it in tiles }
        // Nobody left: the next presenter must not start in drawing mode.
        if (tiles.isEmpty()) {
            drawing = false
            pen = 0
            tidy = true
        }
        if (active?.let { it in tiles } != true) active = null
        if (spotlight?.let { it in tiles } != true) spotlight = null
    }

    /** Turns drawing on or off. Off ends any stroke in progress. */
    fun setDrawing(on: Boolean) {
        drawing = on
        if (!on) active = null
    }

    /** Ends the stroke in progress if its tile is not among `shown`. */
    fun endStrokeUnlessShown(shown: Collection<K>) {
        val a = active
        if (!drawing || a == null || a !in shown) active = null
    }

    /**
     * Feeds one frame of pointer input on `tile`, whose picture is `picture`:
     * `downAt` is where the finger is, or `null` once it is lifted. Pass the
     * result of [Presenter.inkPosition] so that two fingers never make ink.
     */
    fun pointer(tile: K, picture: Rect, downAt: Point?) {
        if (downAt != null) {
            val point = Mapping.normalise(picture, downAt)
            if (active == tile) extend(picture, point) else begin(tile, point)
        } else if (active == tile) {
            active = null
            if (tidy) tidyLast(tile, picture)
        }
    }

    private fun begin(tile: K, point: Point) {
        val rgb = PENS[minOf(pen, PENS.size - 1)].rgb
        strokes.getOrPut(tile) { ArrayList() }.add(Growing(rgb, mutableListOf(point), null))
        history.add(tile)
        active = tile
        if (history.size > MAX_STROKES) {
            // history and each tile's strokes are both oldest first.
            val oldest = history.removeAt(0)
            strokes[oldest]?.let { if (it.isNotEmpty()) it.removeAt(0) }
        }
    }

    /**
     * Replaces the last stroke on `tile` by the shape it looks like, if any.
     * Recognised in pixels, then stored back in 0..1 like any stroke. It stays
     * one stroke in history, so one Undo removes the shape.
     */
    private fun tidyLast(tile: K, picture: Rect) {
        val stroke = strokes[tile]?.lastOrNull() ?: return
        val onScreen = stroke.points.map { Mapping.denormalise(picture, it) }
        val shape = Tidy.recognise(onScreen) ?: return
        val (points, head) = shape.outline()
        stroke.points = points.mapTo(ArrayList()) { Mapping.normalise(picture, it) }
        stroke.head = head?.map { Mapping.normalise(picture, it) }
    }

    private fun extend(picture: Rect, point: Point) {
        val tile = active ?: return
        val stroke = strokes[tile]?.lastOrNull() ?: return
        val last = stroke.points.lastOrNull()
        val farEnough = last == null ||
            (Mapping.denormalise(picture, last) - Mapping.denormalise(picture, point)).length() >= MIN_STEP
        if (farEnough) {
            if (stroke.points.size >= MAX_POINTS) stroke.points.removeAt(0)
            stroke.points.add(point)
        }
    }

    /** Removes the last stroke drawn, on any tile. */
    fun undo() {
        if (history.isEmpty()) return
        val tile = history.removeAt(history.size - 1)
        strokes[tile]?.let { if (it.isNotEmpty()) it.removeAt(it.size - 1) }
        if (active == tile) active = null
    }

    /** Removes every stroke on every tile. */
    fun clear() {
        strokes.clear()
        history.clear()
        active = null
    }

    /** Whether a stroke is being drawn right now. */
    val isStroking: Boolean get() = active != null

    /** Whether any stroke is kept, on any tile. */
    fun hasStrokes(): Boolean = history.isNotEmpty()

    /** Tiles in the order their strokes were drawn, oldest first (a copy). */
    fun history(): List<K> = history.toList()

    /** The strokes of `tile`, oldest first, as copies. */
    fun strokesOn(tile: K): List<Stroke> =
        strokes[tile].orEmpty().map { Stroke(it.rgb, it.points.toList(), it.head) }

    /** Tiles that have at least one stroke. */
    fun tilesWithStrokes(): Set<K> = strokes.filterValues { it.isNotEmpty() }.keys

    /** What to paint for the strokes of `tile` over its `picture`, oldest first. */
    fun ink(tile: K, picture: Rect): List<Ink> = strokes[tile].orEmpty().map { s ->
        val points = s.points.map { Mapping.denormalise(picture, it) }
        if (points.size == 1) {
            Ink.Dot(s.rgb, points[0], PEN_WIDTH / 2f)
        } else {
            val head = s.head?.let { wings ->
                points.lastOrNull()?.let { tip ->
                    listOf(Mapping.denormalise(picture, wings[0]), tip, Mapping.denormalise(picture, wings[1]))
                }
            }
            Ink.Line(s.rgb, points, head, PEN_WIDTH)
        }
    }

    companion object {
        /** Pens to choose from. White first: it shows on most slides. */
        val PENS: List<Pen> = listOf(
            Pen("White", 0xFFFFFF),
            Pen("Yellow", 0xFDDE6E), // openplay-ui WARNING
            Pen("Red", 0xFF4F1A), // openplay-ui DANGER
            // Not SUCCESS: that is so light that it looks like the white pen.
            Pen("Green", 0x009E73),
            Pen("Blue", 0x3D84FF), // openplay-ui ACCENT
        )

        const val PEN_WIDTH: Float = 4f

        /** Limits, because every stroke is painted on every frame. The oldest go first. */
        const val MAX_STROKES: Int = 500
        const val MAX_POINTS: Int = 2000

        /** A point closer than this (in screen pixels) to the last one adds nothing. */
        const val MIN_STEP: Float = 1f
    }
}
