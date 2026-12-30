package org.openplay.core.net

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId

/** When a question's buttons work: not at once, and not at once again after the page was away. */
class ArmedKeyTest {
    private var now = 0L

    @Test
    fun `a new question is armed after the delay, and another starts again`() {
        val arm = ArmedKey { now }
        arm.show("a")
        assertFalse(arm.armed("a"))
        assertEquals(800L, arm.msUntilArmed())
        now = 800
        arm.show("a")
        assertTrue(arm.armed("a"), "drawing it again does not start over")
        assertFalse(arm.armed("b"))
        arm.show("b")
        assertFalse(arm.armed("b"))
        arm.show(null)
        now = 5_000
        assertFalse(arm.armed(null))
    }

    @Test
    fun `coming back to the front disarms the question that waited`() {
        val arm = ArmedKey { now }
        arm.show("a")
        now = 60_000
        assertTrue(arm.armed("a"))
        arm.rearm()
        assertFalse(arm.armed("a"))
        now += 799
        assertFalse(arm.armed("a"))
        now += 1
        assertTrue(arm.armed("a"))
    }

    @Test
    fun `an answered question cannot be answered again`() {
        val arm = ArmedKey { now }
        arm.show("a")
        now = 800
        arm.answered()
        assertFalse(arm.armed("a"))
    }

    @Test
    fun `the Allow prompt is disarmed on coming back too`() {
        val slot = QuestionSlot { now }
        val status = GateStatus.PendingConsent("Laptop", 1L, PromptId(1), viaRelay = false)
        val prompt = slot.show(status)
        now = 800
        assertTrue(slot.armed(prompt))
        slot.rearm()
        assertFalse(slot.armed(prompt))
    }
}
