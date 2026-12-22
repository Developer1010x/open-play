package org.openplay.core.drawing

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import kotlin.math.abs

/** The `picture_rect` tests of layout.rs and the presenter tests of actions.rs, ported. */
class MappingAndPresenterTest {
    private fun contains(outer: Rect, inner: Rect) =
        inner.min.x >= outer.min.x && inner.min.y >= outer.min.y && inner.max.x <= outer.max.x && inner.max.y <= outer.max.y

    @Test
    fun `a matching picture is drawn pixel for pixel`() {
        val screen = rect(0f, 0f, 1920f, 1080f)
        assertEquals(screen, Mapping.pictureRect(screen, 1920f, 1080f, 1f))
        assertEquals(screen, Mapping.pictureRect(screen, 3840f, 2160f, 2f))
        val r = Mapping.pictureRect(rect(0f, 0f, 1366f, 768f), 1364f, 768f, 1f)
        assertEquals(p(1364f, 768f), r.size)
        assertEquals(p(1f, 0f), r.min)
    }

    @Test
    fun `a picture of another size fills the area keeping its shape`() {
        val screen = rect(0f, 0f, 1920f, 1080f)
        assertEquals(screen, Mapping.pictureRect(screen, 1280f, 720f, 1f))
        assertEquals(screen, Mapping.pictureRect(screen, 3840f, 2160f, 1f))
        val r = Mapping.pictureRect(screen, 1600f, 1200f, 1f)
        assertEquals(p(1440f, 1080f), r.size)
        assertEquals(p(240f, 0f), r.min)
        val s = Mapping.pictureRect(screen, 1001f, 1000f, 1.5f)
        assertEquals(roundHalfAway(s.min.x * 1.5f), s.min.x * 1.5f)
        assertTrue(contains(screen, s), "$s")
    }

    @Test
    fun `snapping never leaves the area`() {
        for (ppp in listOf(1f, 1.25f, 1.5f, 2f)) {
            for (offset in listOf(0f, 0.3f, 0.5f, 0.7f)) {
                for ((w, h) in listOf(1000.4f to 700.6f, 1440f to 900f, 961.5f to 540.5f)) {
                    val area = rect(offset, offset * 2f, w, h)
                    for ((iw, ih) in listOf(1920f to 1080f, 1001f to 999f, 1440f to 900f)) {
                        val r = Mapping.pictureRect(area, iw, ih, ppp)
                        assertTrue(contains(area, r), "$ppp $area: $r")
                        for (v in listOf(r.min.x, r.min.y, r.max.x, r.max.y)) {
                            val px = v * ppp
                            assertTrue(abs(px - roundHalfAway(px)) < 1e-3f, "$ppp $area: $r")
                        }
                    }
                }
            }
        }
    }

    @Test
    fun `a picture slightly larger than the area is shrunk not cut`() {
        val area = rect(0f, 0f, 1440f, 900f)
        assertTrue(contains(area, Mapping.pictureRect(area, 1450f, 905f, 1f)))
        assertEquals(p(1432f, 895f), Mapping.pictureRect(area, 1432f, 895f, 1f).size)
    }

    @Test
    fun `a picture without a size takes the area`() {
        val screen = rect(0f, 0f, 800f, 600f)
        assertEquals(screen, Mapping.pictureRect(screen, 0f, 0f, 1f))
        assertEquals(screen, Mapping.pictureRect(screen, 10f, 10f, 0f))
    }

    @Test
    fun `rounding is Rust's, halves away from zero`() {
        assertEquals(3f, roundHalfAway(2.5f))
        assertEquals(-3f, roundHalfAway(-2.5f))
        assertEquals(2f, roundHalfAway(2.4999998f))
        assertEquals(0f, roundHalfAway(0.49999997f))
    }

    @Test
    fun `the spotlight goes round with the even grid in between`() {
        val tiles = listOf(1L, 2L)
        var s: Long? = null
        for (expected in listOf(1L, 2L, null, 1L)) {
            s = Presenter.moveSpotlight(tiles, s, 1, false)
            assertEquals(expected, s)
        }
        for (expected in listOf(null, 2L, 1L)) {
            s = Presenter.moveSpotlight(tiles, s, tiles.size, false)
            assertEquals(expected, s)
        }
        // Nothing to choose from, and never over a second screen.
        assertNull(Presenter.moveSpotlight(tiles.subList(0, 1), null, 1, false))
        assertNull(Presenter.moveSpotlight(tiles, null, 1, true))
        // A spotlight on a sender which left counts as the grid.
        assertEquals(1L, Presenter.moveSpotlight(tiles, 9L, 1, false))
    }

    @Test
    fun `drawing needs a sender`() {
        val board = Board<Long>()
        Presenter.toggleDrawing(board, 0)
        assertFalse(board.drawing)
        Presenter.toggleDrawing(board, 1)
        assertTrue(board.drawing)
        Presenter.toggleDrawing(board, 1)
        assertFalse(board.drawing)
    }

    @Test
    fun `two fingers make no ink`() {
        val at = p(5f, 5f)
        assertEquals(at, Presenter.inkPosition(at, false))
        assertNull(Presenter.inkPosition(at, true))
        assertNull(Presenter.inkPosition(null, false))
        val board = Board<Long>().apply { setDrawing(true) }
        board.pointer(1, rect(0f, 0f, 10f, 10f), Presenter.inkPosition(at, true))
        assertFalse(board.hasStrokes())
    }
}
