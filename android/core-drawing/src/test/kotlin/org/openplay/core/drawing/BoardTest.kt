package org.openplay.core.drawing

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import kotlin.math.abs
import kotlin.math.sin

/** The tests of `annotate.rs`, ported, plus the Android-only parts. */
class BoardTest {
    private fun draw(board: Board<Long>, id: Long, picture: Rect, points: List<Point>) {
        for (pt in points) board.pointer(id, picture, pt)
        board.pointer(id, picture, null)
    }

    private fun points(board: Board<Long>, id: Long) = board.strokesOn(id).map { it.points }

    @Test
    fun `a stroke stays on the same spot of the picture when resized`() {
        val board = Board<Long>()
        val small = rect(100f, 50f, 400f, 200f)
        draw(board, 1, small, listOf(p(100f, 50f), p(300f, 150f), p(300f, 150f)))
        // Repeated points are not stored twice.
        assertEquals(listOf(listOf(p(0f, 0f), p(0.5f, 0.5f))), points(board, 1))
        val large = rect(0f, 0f, 800f, 400f)
        assertEquals(p(400f, 200f), Mapping.denormalise(large, p(0.5f, 0.5f)))
    }

    @Test
    fun `turning the phone keeps a stroke on the same spot of the picture`() {
        // A 16:9 picture letterboxed in a portrait view, then the view turned.
        val portrait = Mapping.pictureRect(rect(0f, 0f, 1080f, 2340f), 1920f, 1080f, 1f)
        val landscape = Mapping.pictureRect(rect(0f, 0f, 2340f, 1080f), 1920f, 1080f, 1f)
        assertEquals(rect(0f, 866f, 1080f, 608f), portrait)
        val board = Board<Long>()
        val middle = portrait.center
        draw(board, 1, portrait, listOf(middle))
        val stored = board.strokesOn(1).single().points.single()
        val back = Mapping.denormalise(landscape, stored)
        assertTrue(abs(back.x - landscape.center.x) < 1f && abs(back.y - landscape.center.y) < 1f, "$back")
    }

    @Test
    fun `a stroke off the picture is kept on its edge`() {
        val picture = rect(0f, 0f, 100f, 100f)
        assertEquals(p(0f, 1f), Mapping.normalise(picture, p(-20f, 250f)))
        // A picture with no size yet does not divide by zero.
        assertTrue(Mapping.normalise(rect(5f, 5f, 0f, 0f), p(9f, 9f)).x.isFinite())
    }

    @Test
    fun `undo removes the last stroke on any tile then clear removes all`() {
        val board = Board<Long>()
        val picture = rect(0f, 0f, 100f, 100f)
        draw(board, 1, picture, listOf(p(10f, 10f)))
        board.pen = 2
        draw(board, 2, picture, listOf(p(20f, 20f), p(30f, 30f)))
        draw(board, 1, picture, listOf(p(40f, 40f)))
        assertEquals(2, points(board, 1).size)
        assertEquals(Board.PENS[2].rgb, board.strokesOn(2)[0].rgb)

        board.undo()
        assertEquals(listOf(listOf(p(0.1f, 0.1f))), points(board, 1))
        assertEquals(1, points(board, 2).size)
        board.undo()
        assertTrue(points(board, 2).isEmpty())

        board.clear()
        assertFalse(board.hasStrokes())
        assertTrue(points(board, 1).isEmpty())
        board.undo() // Nothing left: no exception.
    }

    @Test
    fun `strokes and points are capped oldest first and undo stays in step`() {
        val board = Board<Long>().apply { tidy = false }
        val picture = rect(0f, 0f, 1000f, 1000f)
        for (i in 0 until Board.MAX_STROKES + 5) {
            draw(board, 1L + (i % 2), picture, listOf(p(i.toFloat(), 0f)))
        }
        assertEquals(Board.MAX_STROKES, board.history().size)
        assertEquals(Board.MAX_STROKES, board.strokesOn(1).size + board.strokesOn(2).size)
        // The first five (x = 0..5) are gone; the oldest left is x = 5.
        assertEquals(p(0.005f, 0f), board.strokesOn(2)[0].points[0])
        while (board.hasStrokes()) board.undo()
        assertTrue(board.tilesWithStrokes().isEmpty())

        val long = (0 until Board.MAX_POINTS + 10).map { p(it * 2f, 0f) }
        val wide = rect(0f, 0f, 8000f, 100f)
        draw(board, 1, wide, long)
        val kept = board.strokesOn(1)[0].points
        assertEquals(Board.MAX_POINTS, kept.size)
        assertEquals(Mapping.normalise(wide, long.last()), kept.last())
    }

    @Test
    fun `points under a pixel apart are skipped`() {
        val board = Board<Long>()
        draw(board, 1, rect(0f, 0f, 100f, 100f), listOf(p(10f, 10f), p(10.4f, 10f), p(11f, 10f)))
        assertEquals(2, points(board, 1)[0].size)
    }

    @Test
    fun `turning drawing off or hiding the tile ends the stroke`() {
        val picture = rect(0f, 0f, 100f, 100f)
        val board = Board<Long>()
        board.setDrawing(true)
        board.pointer(1, picture, p(10f, 10f))
        board.setDrawing(false)
        assertNull(board.active)
        board.setDrawing(true)
        board.pointer(1, picture, p(90f, 90f))
        assertEquals(2, points(board, 1).size)

        board.endStrokeUnlessShown(listOf(1L))
        assertEquals(1L, board.active)
        board.endStrokeUnlessShown(listOf(2L))
        assertNull(board.active)
    }

    @Test
    fun `drawing mode does not outlive the last sender`() {
        val board = Board<Long>()
        board.setDrawing(true)
        board.pen = 3
        board.retain(listOf(1L))
        assertTrue(board.drawing)
        board.retain(emptyList())
        assertFalse(board.drawing)
        assertEquals(0, board.pen)
    }

    @Test
    fun `a rough circle is snapped and stays round when the picture is resized`() {
        val board = Board<Long>()
        val picture = rect(40f, 20f, 800f, 450f)
        draw(board, 1, picture, noisyCircle(p(440f, 245f), 120f))
        val strokes = points(board, 1)
        assertEquals(1, strokes.size)
        val stored = strokes[0]
        assertTrue(stored.all { it.x in 0f..1f && it.y in 0f..1f })
        val large = rect(0f, 0f, 1600f, 900f)
        val centre = Mapping.denormalise(large, Mapping.normalise(picture, p(440f, 245f)))
        for (pt in stored) {
            val r = (Mapping.denormalise(large, pt) - centre).length()
            assertTrue(abs(r - 240f) < 20f, "radius $r")
        }
        val onScreen = stored.map { Mapping.denormalise(picture, it) }
        val fitted = Rect.fromPoints(onScreen).center
        val radii = onScreen.map { (it - fitted).length() }
        assertTrue(radii.max() - radii.min() < 1f, "${radii.min()}..${radii.max()}")
    }

    private val arrow = jitteredPath(
        listOf(p(50f, 300f), p(400f, 300f), p(355f, 272f), p(400f, 300f), p(355f, 328f)),
        25,
        2f,
    )

    @Test
    fun `undo removes a snapped shape in one step`() {
        val board = Board<Long>()
        val picture = rect(0f, 0f, 600f, 400f)
        draw(board, 1, picture, listOf(p(10f, 10f)))
        draw(board, 1, picture, arrow)
        val last = board.strokesOn(1).last()
        assertEquals(2, last.points.size, "shaft only")
        assertNotNull(last.head, "arrowhead kept")

        board.undo()
        assertEquals(listOf(listOf(p(10f / 600f, 10f / 400f))), points(board, 1))
        board.undo()
        assertFalse(board.hasStrokes())
    }

    @Test
    fun `tidy off or a scribble keeps the stroke as drawn`() {
        val picture = rect(0f, 0f, 600f, 400f)
        val line = (0..40).map { i -> p(50f + 10f * i, 100f + 4f * sin(i.toFloat())) }

        val board = Board<Long>().apply { tidy = false }
        draw(board, 1, picture, line)
        assertEquals(line.size, points(board, 1)[0].size)

        board.retain(emptyList())
        assertTrue(board.tidy)
        draw(board, 1, picture, line)
        assertEquals(2, points(board, 1)[0].size, "snapped to a line")

        val w = Wobble()
        val scribble = (0 until 60).map { p(300f + 80f * w.next(), 200f + 80f * w.next()) }
        val fresh = Board<Long>()
        draw(fresh, 1, picture, scribble)
        assertEquals(listOf(scribble.map { Mapping.normalise(picture, it) }), points(fresh, 1))
    }

    @Test
    fun `a stroke cut short by turning draw off is not tidied`() {
        val picture = rect(0f, 0f, 600f, 400f)
        val board = Board<Long>()
        board.setDrawing(true)
        for (i in 0..20) board.pointer(1, picture, p(50f + 20f * i, 100f))
        board.setDrawing(false)
        board.pointer(1, picture, null)
        assertEquals(21, points(board, 1)[0].size)
    }

    @Test
    fun `a sender leaving takes its strokes and spotlight with it`() {
        val board = Board<Long>()
        val picture = rect(0f, 0f, 100f, 100f)
        draw(board, 1, picture, listOf(p(10f, 10f)))
        board.pointer(2, picture, p(5f, 5f))
        board.spotlight = 2

        board.retain(listOf(1L))
        assertTrue(points(board, 2).isEmpty())
        assertNull(board.active)
        assertNull(board.spotlight)
        assertEquals(1, points(board, 1).size)
        board.undo()
        assertFalse(board.hasStrokes())
    }

    @Test
    fun `ink is a dot for one point and a line with its arrowhead otherwise`() {
        val board = Board<Long>()
        val picture = rect(0f, 0f, 600f, 400f)
        draw(board, 1, picture, listOf(p(10f, 10f)))
        draw(board, 1, picture, arrow)
        val ink = board.ink(1, rect(0f, 0f, 1200f, 800f))
        val dot = ink[0] as Ink.Dot
        assertTrue((dot.center - p(20f, 20f)).length() < 1e-4f, "${dot.center}")
        assertEquals(Board.PEN_WIDTH / 2f, dot.radius)
        val line = ink[1] as Ink.Line
        assertEquals(2, line.points.size)
        val head = line.head!!
        assertEquals(3, head.size)
        assertEquals(line.points.last(), head[1], "the wings meet at the tip")
    }

    @Test
    fun `a negative pen is refused and one past the end draws with the last pen`() {
        val board = Board<Long>()
        assertThrows<IllegalArgumentException> { board.pen = -1 }
        board.pen = 9
        draw(board, 1, rect(0f, 0f, 10f, 10f), listOf(p(1f, 1f)))
        assertEquals(Board.PENS.last().rgb, board.strokesOn(1)[0].rgb)
    }
}
