package org.openplay.app.receive

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Test

/**
 * The status line of each cast phase (no "ended", "failed", "stopped" or "error" while live, the
 * sender named) and the Second Screen size picked for a screen.
 */
class CastStatusTest {
    @Test
    fun `no live status says ended, failed, stopped or error`() {
        for (phase in CastPhase.entries) {
            val text = CastStatus.text(phase, "Laptop").lowercase()
            for (word in listOf("ended", "failed", "stopped", "error")) {
                assertFalse(word in text, "$phase: \"$text\" says $word")
            }
        }
    }

    @Test
    fun `each phase names the sender`() {
        for (phase in CastPhase.entries) assertEquals(true, "Laptop" in CastStatus.text(phase, "Laptop"), phase.name)
    }

    @Test
    fun `second screen size is the largest offered that fits the screen in landscape`() {
        assertEquals(2560 to 1440, CastStatus.secondScreenSize(2560, 1600)) // 16:10 tablet
        assertEquals(2560 to 1440, CastStatus.secondScreenSize(1600, 2560)) // held upright
        assertEquals(1920 to 1080, CastStatus.secondScreenSize(1920, 1200))
        assertEquals(1920 to 1080, CastStatus.secondScreenSize(1920, 1080))
        assertEquals(1280 to 720, CastStatus.secondScreenSize(1340, 800))
        assertEquals(3840 to 2160, CastStatus.secondScreenSize(3840, 2160))
        assertEquals(1280 to 720, CastStatus.secondScreenSize(800, 480), "smaller than every size: the smallest")
    }
}
