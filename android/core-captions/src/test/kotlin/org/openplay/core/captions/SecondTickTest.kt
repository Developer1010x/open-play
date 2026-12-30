package org.openplay.core.captions

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/** The captions' timer comes round once a second however often the screen is redrawn. */
class SecondTickTest {
    private var now = 0L
    private val waiting = mutableMapOf<Runnable, Long>()
    private var ticks = 0
    private val timer = SecondTick(
        post = { r, delay -> waiting[r] = now + delay },
        cancel = { waiting.remove(it) },
        action = { ticks++ },
    )

    private fun pass(ms: Long) {
        now += ms
        for ((r, at) in waiting.toMap()) {
            if (at <= now) {
                waiting.remove(r)
                r.run()
            }
        }
    }

    @Test
    fun `redraws do not put the tick off`() {
        repeat(20) {
            timer.keep(true)
            pass(500)
        }
        assertEquals(10, ticks)
    }

    @Test
    fun `nothing waits once off, and it starts again`() {
        timer.keep(true)
        timer.keep(false)
        pass(5_000)
        assertEquals(0, ticks)
        assertEquals(0, waiting.size)
        timer.keep(true)
        pass(1_000)
        assertEquals(1, ticks)
    }
}
