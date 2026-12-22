package org.openplay.core.drawing

/**
 * Who may draw, and how presenter control moves between senders. Ported from
 * the receiver window (crates/apps/openplay-receiver/src/window/actions.rs and
 * video.rs). Only the person at the board draws: a sender cannot draw, see the
 * ink, or turn drawing on, because nothing about drawing is sent anywhere.
 */
object Presenter {
    /**
     * Where a touch makes ink: nowhere while two fingers are down, which is a
     * gesture or a resting hand, not a pen (`ink_position`, video.rs).
     */
    fun inkPosition(downAt: Point?, twoFingers: Boolean): Point? = downAt.takeIf { !twoFingers }

    /**
     * The Draw button or shortcut: there is nothing to draw on without a
     * sender, so with none it does nothing (`Action::Drawing`, actions.rs).
     * While drawing, a touch on a tile is ink and never presses a button.
     */
    fun <K : Any> toggleDrawing(board: Board<K>, senders: Int) {
        if (senders > 0) board.setDrawing(!board.drawing)
    }

    /**
     * The sender shown large after moving `by` places along `tiles` (the even
     * grid, `null`, is one place too, after the last sender): next is `by = 1`,
     * previous is `by = tiles.size`. With fewer than two senders, or while a
     * second screen fills the window, the spotlight does not move
     * (`move_spotlight`, actions.rs). The caller also clears any single tile
     * shown full window, as Rust does.
     */
    fun <K : Any> moveSpotlight(tiles: List<K>, spotlight: K?, by: Int, secondScreen: Boolean): K? {
        if (tiles.size < 2 || secondScreen) return spotlight
        require(by >= 0) { "by must not be negative" }
        val grid = tiles.size
        val now = tiles.indexOf(spotlight).takeIf { spotlight != null && it >= 0 } ?: grid
        val next = ((now.toLong() + by) % (grid + 1)).toInt()
        return tiles.getOrNull(next)
    }
}
