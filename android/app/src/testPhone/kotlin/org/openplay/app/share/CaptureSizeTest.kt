package org.openplay.app.share

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/** `ShareMedia.captureSize`: the capture is scaled to a long side of at most 1280 with even sides. */
class CaptureSizeTest {
    @Test
    fun `the long side is at most 1280 and both sides are even, as H264 encoders need`() {
        assertEquals(576 to 1280, ShareMedia.captureSize(1080, 2400))
        assertEquals(1280 to 576, ShareMedia.captureSize(2400, 1080))
        assertEquals(720 to 1280, ShareMedia.captureSize(1080, 1920))
        assertEquals(800 to 600, ShareMedia.captureSize(800, 600))
        assertEquals(798 to 600, ShareMedia.captureSize(799, 601))
        for ((w, h) in listOf(1080 to 2340, 1440 to 3120, 1179 to 2556, 2 to 2, 1 to 1)) {
            val (cw, ch) = ShareMedia.captureSize(w, h)
            assert(cw % 2 == 0 && ch % 2 == 0 && maxOf(cw, ch) <= ShareMedia.MAX_LONG_SIDE && cw >= 2 && ch >= 2) { "$w x $h -> $cw x $ch" }
        }
    }
}
