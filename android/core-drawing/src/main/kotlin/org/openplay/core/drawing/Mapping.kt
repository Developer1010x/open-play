package org.openplay.core.drawing

import kotlin.math.ceil
import kotlin.math.floor

/**
 * Where the video picture goes on screen, and how a touch maps onto it.
 * Ported from `picture_rect` (crates/apps/openplay-receiver/src/window/layout.rs)
 * and `normalise`/`denormalise` (window/annotate.rs).
 *
 * Strokes are kept in 0..1 across the picture, not the view. So a stroke stays
 * on the same spot of the picture when the letterbox bars change, the tile is
 * resized, or the phone or board is turned (the view gets a new size and
 * [pictureRect] is worked out again; nothing else is needed). The desktop has
 * no rotation of its own, so neither has this port.
 */
object Mapping {
    /**
     * How much smaller than its area a picture may be and still be drawn 1:1,
     * to absorb rounding between pixels and points (`SNAP`).
     */
    const val SNAP: Float = 0.01f

    /**
     * Where a picture of `imageWidth` x `imageHeight` physical pixels goes in
     * `area` (in points; `pixelsPerPoint` is the screen's density): pixel for
     * pixel when its size matches, else as large as fits keeping its shape,
     * centred, both corners on whole pixels, never past the area's edges. An
     * image or density with no size takes the whole area.
     */
    fun pictureRect(area: Rect, imageWidth: Float, imageHeight: Float, pixelsPerPoint: Float): Rect {
        if (imageWidth <= 0f || imageHeight <= 0f || pixelsPerPoint <= 0f) return area
        // Worked in physical pixels, within the whole ones inside the area, so
        // rounding never takes the picture past an edge.
        val loX = ceil(area.min.x * pixelsPerPoint)
        val loY = ceil(area.min.y * pixelsPerPoint)
        val roomX = floor(area.max.x * pixelsPerPoint) - loX
        val roomY = floor(area.max.y * pixelsPerPoint) - loY
        if (roomX <= 0f || roomY <= 0f) return area
        var scale = minOf(roomX / imageWidth, roomY / imageHeight)
        // Only when it fits: snapping a picture a little larger than the area
        // would cut off its edges.
        if (scale >= 1f && scale <= 1f + SNAP) scale = 1f
        val sizeX = minOf(roundHalfAway(imageWidth * scale), roomX)
        val sizeY = minOf(roundHalfAway(imageHeight * scale), roomY)
        val minX = loX + floor((roomX - sizeX) / 2f)
        val minY = loY + floor((roomY - sizeY) / 2f)
        return Rect.fromMinSize(
            minX / pixelsPerPoint,
            minY / pixelsPerPoint,
            sizeX / pixelsPerPoint,
            sizeY / pixelsPerPoint,
        )
    }

    /** Screen position to 0..1 across `picture`, kept on the picture. */
    fun normalise(picture: Rect, pos: Point): Point {
        val size = Point(maxOf(picture.width, 1f), maxOf(picture.height, 1f))
        val p = (pos - picture.min).div(size)
        return Point(p.x.coerceIn(0f, 1f), p.y.coerceIn(0f, 1f))
    }

    /** 0..1 across `picture` back to a screen position. */
    fun denormalise(picture: Rect, p: Point): Point = picture.min + p.times(picture.size)
}
