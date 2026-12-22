package org.openplay.core.input

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.InputEvent

/** Ports of the sender tests in crates/abilities/openplay-abilities/tests/shared_input.rs. */
class SenderInputTest {
    private val a = 30
    private val ctrl = 29
    private val left = 0x110

    private fun grant() = AuthenticatedGranted.of(Ability.INPUT, true)!!

    @Test
    fun `the sender arms only with an authenticated grant`() {
        assertNull(AuthenticatedGranted.of(Ability.INPUT, false))
        assertNull(AuthenticatedGranted.of(Ability.CAST, true))
        val s = SenderInput()
        assertEquals(SenderState.IDLE, s.state)
        assertEquals(SenderError.NOT_ARMED, s.beginCapture())
        assertNull(s.capture(InputEvent.Key(a, true)))
        assertNull(s.arm(grant()))
        assertNull(s.capture(InputEvent.Key(a, true)))
        assertNull(s.beginCapture())
        assertEquals(InputEvent.Key(a, true), s.capture(InputEvent.Key(a, true))!!.event)
        assertEquals(SenderError.ALREADY_ARMED, s.arm(grant()))
        s.release()
        assertEquals(SenderState.RELEASED, s.state)
        assertNull(s.capture(InputEvent.Key(a, true)))
        assertTrue(s.release().isEmpty())
        assertEquals(SenderError.NOT_ARMED, s.beginCapture())
        assertNull(s.arm(grant()))
        assertEquals(SenderState.ARMED, s.state)
    }

    @Test
    fun `a grant arms once`() {
        val g = grant()
        val s = SenderInput()
        assertNull(s.arm(g))
        s.release()
        assertThrows<IllegalStateException> { s.arm(g) }
        assertEquals(SenderState.RELEASED, s.state)
    }

    @Test
    fun `the sender releases what it sent down`() {
        val s = SenderInput()
        s.arm(grant())
        s.beginCapture()
        s.capture(InputEvent.Key(ctrl, true))!!
        s.capture(InputEvent.Key(a, true))!!
        s.capture(InputEvent.Key(a, false))!!
        s.capture(InputEvent.Button(left, true))!!
        s.capture(InputEvent.PointerMotion(1.0, 1.0))!!
        assertEquals(
            listOf(InputEvent.Key(ctrl, false), InputEvent.Button(left, false)),
            s.release().map { it.event },
        )
        assertEquals(SenderState.RELEASED, s.state)
        assertTrue(s.release().isEmpty())
    }

    @Test
    fun `nothing prints an event`() {
        val s = SenderInput()
        s.arm(grant())
        s.beginCapture()
        val out = s.capture(InputEvent.Key(0xBEEF, true))!!
        assertEquals("OutboundInput { .. }", out.toString())
        assertEquals("SenderInput { .. }", s.toString())
        assertEquals("AuthenticatedGranted { .. }", grant().toString())
        assertEquals("[OutboundInput { .. }]", listOf(out).toString())
    }
}
