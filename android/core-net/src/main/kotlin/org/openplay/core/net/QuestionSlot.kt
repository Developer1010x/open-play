package org.openplay.core.net

import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId

/**
 * Which question (the Allow prompt or the code) is on screen, and whether its
 * buttons work yet: a port of `crates/apps/openplay-receiver/src/window/question.rs`.
 * A new question's buttons stay off for [ARM_AFTER_MS], so that a tap meant for
 * the last one, or a tap already on its way, does not answer it.
 *
 * Not thread-safe: the UI thread owns it. [clock] is monotonic milliseconds.
 */
class QuestionSlot(private val clock: () -> Long = { System.nanoTime() / 1_000_000 }) {
    /** A question, by kind and prompt. Two different questions never compare equal. */
    data class Question(val code: Boolean, val prompt: PromptId)

    private var shown: Question? = null
    private var since = 0L

    /** Call on every status the screen draws; returns the question on screen. */
    fun show(status: GateStatus): Question? {
        val now = when (status) {
            is GateStatus.PendingConsent -> Question(false, status.prompt)
            is GateStatus.ShowingCode -> Question(true, status.prompt)
            GateStatus.Waiting -> null
        }
        if (now != shown) {
            shown = now
            since = clock()
        }
        return shown
    }

    /** The page is coming back into view: the question on it waits again. */
    fun rearm() {
        since = clock()
    }

    /** Whether [question] is the one on screen and has been up long enough to be answered. */
    fun armed(question: Question?): Boolean =
        question != null && question == shown && clock() - since >= ARM_AFTER_MS

    /** Milliseconds until the shown question's buttons work; 0 when they do. */
    fun msUntilArmed(): Long = shown?.let { (ARM_AFTER_MS - (clock() - since)).coerceAtLeast(0) } ?: 0

    companion object {
        /** `ARM_AFTER` in question.rs. */
        const val ARM_AFTER_MS = 800L
    }
}
