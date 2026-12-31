package org.openplay.app.receive

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/** The question asked before remembered devices are forgotten. */
class ForgetWordingTest {
    @Test
    fun `the question says what forgetting costs, and offers Forget or Cancel`() {
        assertEquals("Forget all remembered devices? Each one will need the code again.", ForgetWording.QUESTION)
        assertEquals("Forget", ForgetWording.FORGET)
        assertEquals("Cancel", ForgetWording.CANCEL)
    }
}
