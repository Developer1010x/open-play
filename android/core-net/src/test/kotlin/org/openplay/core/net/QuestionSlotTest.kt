package org.openplay.core.net

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId

/** The cases of `question.rs`'s tests, for the prompt and the code. */
class QuestionSlotTest {
    private var now = 1_000L
    private val slot = QuestionSlot { now }
    private val connection: ConnectionId = 1L

    private fun prompt(id: Long) = GateStatus.PendingConsent("Laptop", connection, PromptId(id), viaRelay = false)

    private fun code(id: Long) = GateStatus.ShowingCode("Laptop", "123456", connection, PromptId(id), viaRelay = false)

    @Test
    fun `a new prompt's buttons wait 800 ms`() {
        val q = slot.show(prompt(1))
        assertFalse(slot.armed(q))
        now += QuestionSlot.ARM_AFTER_MS - 1
        assertEquals(q, slot.show(prompt(1)))
        assertFalse(slot.armed(q))
        assertEquals(1, slot.msUntilArmed())
        now += 1
        assertTrue(slot.armed(slot.show(prompt(1))))
        assertEquals(0, slot.msUntilArmed())
    }

    @Test
    fun `the code page after Allow waits again`() {
        slot.show(prompt(1))
        now += 5_000
        assertTrue(slot.armed(slot.show(prompt(1))))
        val q = slot.show(code(1))
        assertFalse(slot.armed(q), "a tap meant for Allow must not cancel the code")
        now += QuestionSlot.ARM_AFTER_MS
        assertTrue(slot.armed(slot.show(code(1))))
    }

    @Test
    fun `a stale question is never armed, nor is nothing`() {
        val old = slot.show(prompt(1))
        now += 5_000
        slot.show(prompt(2))
        now += 5_000
        assertFalse(slot.armed(old))
        assertNull(slot.show(GateStatus.Waiting))
        assertFalse(slot.armed(null))
        // Back after Waiting: the clock starts again.
        assertFalse(slot.armed(slot.show(prompt(2))))
    }
}
