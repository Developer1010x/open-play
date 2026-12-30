package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import org.openplay.core.captions.RecognizerRestarts.Next

/** When the recogniser is started again after a sentence or a fault, and when captions give up. */
class RecognizerRestartsTest {
    private val restarts = RecognizerRestarts()
    private val problem = Next.GiveUp(Notice.RECOGNITION_PROBLEM)

    @Test
    fun `after each sentence it starts again, for as long as it works`() {
        repeat(100) { assertEquals(Next.Again(100), restarts.results()) }
    }

    @Test
    fun `permission, language and network are not tried again`() {
        assertEquals(Next.GiveUp(Notice.PERMISSION_NEEDED), restarts.error(9, 0))
        assertEquals(Next.GiveUp(Notice.NO_LANGUAGE), restarts.error(12, 0))
        assertEquals(Next.GiveUp(Notice.NO_LANGUAGE), restarts.error(13, 0))
        for (code in listOf(1, 2, 4)) assertEquals(problem, RecognizerRestarts().error(code, 0), "$code")
    }

    @Test
    fun `three faults in a row give up, words in between do not`() {
        assertEquals(Next.Again(500), restarts.error(11, 0))
        assertEquals(Next.Again(500), restarts.error(8, 0))
        restarts.heard()
        assertEquals(Next.Again(500), restarts.error(5, 0))
        assertEquals(Next.Again(500), restarts.error(3, 0))
        assertEquals(problem, restarts.error(99, 0))
    }

    @Test
    fun `sessions that take none of the sound give up, however well they seem to go`() {
        // Words and slow ends, over and over, from a recogniser listening to something else.
        repeat(RecognizerRestarts.MAX_UNFED - 1) {
            restarts.heard()
            assertEquals(Next.Again(100), restarts.judge(restarts.results(), fed = false))
        }
        assertEquals(Next.GiveUp(Notice.NOT_LISTENING), restarts.judge(restarts.results(), fed = false))
    }

    @Test
    fun `one fed session starts the count again, and another reason to give up is kept`() {
        repeat(3) {
            repeat(RecognizerRestarts.MAX_UNFED - 1) { restarts.judge(restarts.results(), fed = false) }
            assertEquals(Next.Again(100), restarts.judge(restarts.results(), fed = true))
        }
        repeat(RecognizerRestarts.MAX_UNFED - 1) { restarts.judge(restarts.results(), fed = false) }
        val refused = Next.GiveUp(Notice.NO_LANGUAGE)
        assertEquals(refused, restarts.judge(refused, fed = false))
    }

    @Test
    fun `a quiet cast goes on, silence reported at once over and over does not`() {
        var now = 0L
        repeat(50) {
            restarts.started(now)
            now += 5_000
            assertEquals(Next.Again(100), restarts.error(6, now))
        }
        repeat(4) {
            restarts.started(now)
            assertEquals(Next.Again(100), restarts.error(7, now + 10))
        }
        restarts.started(now)
        assertEquals(problem, restarts.error(7, now + 10))
    }
}
