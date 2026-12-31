package org.openplay.app.receive

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId

/** The notice of a waiting request on the pages other than the receiving one. */
class RequestAlertTest {
    private val waiting = GateStatus.PendingConsent("Laptop", 7, PromptId(3), false)

    @Test
    fun `a request waiting for Allow is told, with the question it belongs to`() {
        val alert = RequestAlert.of(waiting)!!
        assertEquals(7L, alert.connection)
        assertEquals(PromptId(3), alert.prompt)
        assertEquals("Laptop\n\n${RequestAlert.NOTE}", alert.message)
    }

    @Test
    fun `nothing waiting, nothing told`() {
        assertNull(RequestAlert.of(GateStatus.Waiting))
        assertNull(RequestAlert.of(null as GateStatus?))
        assertNull(RequestAlert.of(ReceiverController.State.Starting))
    }

    @Test
    fun `the notice offers no way to allow`() {
        for (button in listOf(RequestAlert.SHOW, RequestAlert.DENY)) assertFalse("Allow" in button, button)
    }
}
