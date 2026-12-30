package org.openplay.core.captions

/**
 * The captions' once-a-second timer. [keep] is called on every redraw, which can
 * be every second or more often (Reach's countdown, a file's progress): a tick
 * already waiting is left alone, so redraws never put it off.
 */
class SecondTick(
    private val post: (Runnable, Long) -> Unit,
    private val cancel: (Runnable) -> Unit,
    private val action: () -> Unit,
) {
    private var on = false
    private var waiting = false
    private val run = object : Runnable {
        override fun run() {
            waiting = false
            action()
            // The action may have turned it off, or on again with a tick already posted.
            keep(on)
        }
    }

    /** Ticks while [on], not at all otherwise. */
    fun keep(on: Boolean) {
        this.on = on
        if (!on) {
            cancel(run)
            waiting = false
        } else if (!waiting) {
            waiting = true
            post(run, PERIOD_MS)
        }
    }

    companion object {
        const val PERIOD_MS = 1_000L
    }
}
