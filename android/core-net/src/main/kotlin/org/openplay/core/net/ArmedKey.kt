package org.openplay.core.net

/**
 * The arming rule of [QuestionSlot] for a question that is not the gate's, named
 * by any [key]: its buttons work only [QuestionSlot.ARM_AFTER_MS] after it was
 * first drawn, and again that long after [rearm], so that a tap already on its
 * way when the app comes back to the front answers nothing.
 *
 * Not thread-safe: the UI thread owns it. [clock] is monotonic milliseconds.
 */
class ArmedKey(private val clock: () -> Long = { System.nanoTime() / 1_000_000 }) {
    private var shown: Any? = null
    private var since = 0L

    /** Call with the question on screen, or `null` for none, each time the page is drawn. */
    fun show(key: Any?) {
        if (key != shown) {
            shown = key
            since = clock()
        }
    }

    /** The page is coming back into view: the wait starts again. */
    fun rearm() {
        since = clock()
    }

    /** A tap answered the question: no second tap answers it. */
    fun answered() {
        shown = null
    }

    /** Whether [key] is the question on screen and has been up long enough to be answered. */
    fun armed(key: Any?): Boolean = key != null && key == shown && clock() - since >= QuestionSlot.ARM_AFTER_MS

    /** Milliseconds until the shown question's buttons work; 0 when they do. */
    fun msUntilArmed(): Long = shown?.let { (QuestionSlot.ARM_AFTER_MS - (clock() - since)).coerceAtLeast(0) } ?: 0
}
