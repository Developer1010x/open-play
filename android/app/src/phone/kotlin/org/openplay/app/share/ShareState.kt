package org.openplay.app.share

import android.os.Handler
import android.os.Looper
import org.openplay.core.sender.ReceiverTarget
import org.openplay.core.sender.ShareControl

/**
 * What the share is doing, for the screen and the notification, and the
 * person's side of the handshake (the typed code, Stop). One share at a time.
 *
 * A live share's status never contains "ended", "failed", "stopped" or "error"
 * (CLAUDE.md, as on the computer); only a finished one may.
 */
object ShareState {
    /** Where the share is: none, connecting, waiting on the receiver (Allow or the code), sharing, or reconnecting. */
    enum class Phase { IDLE, CONNECTING, WAITING, SHARING, RECONNECTING }

    /** What the screen and the notification draw of the share. */
    data class View(
        val phase: Phase = Phase.IDLE,
        val status: String = "",
        val receiver: String? = null,
        /** The receiver showed a code: the code field is shown. */
        val wantsCode: Boolean = false,
        val sound: Boolean = false,
    ) {
        val live: Boolean get() = phase != Phase.IDLE
    }

    private val main = Handler(Looper.getMainLooper())
    private val listeners = mutableListOf<(View) -> Unit>()

    @Volatile
    var view = View()
        private set

    @Volatile
    private var code: String? = null

    @Volatile
    private var stopped = false

    /**
     * The Reach target on its way from the page to the service. Held here and not
     * in the Intent, which Android keeps and can show: it holds the typed ID.
     */
    private var reach: ReceiverTarget.Reach? = null

    internal fun handOver(target: ReceiverTarget.Reach) {
        reach = target
    }

    /** The target handed over, once. Main thread, as [handOver]. */
    internal fun takeReach(): ReceiverTarget.Reach? = reach.also { reach = null }

    /** Main thread. */
    fun observe(listener: (View) -> Unit) {
        listeners += listener
        listener(view)
    }

    /** Removes a listener added with [observe]. */
    fun unobserve(listener: (View) -> Unit) {
        listeners -= listener
    }

    internal fun publish(next: View) {
        view = next
        main.post { listeners.toList().forEach { it(next) } }
    }

    internal fun update(change: (View) -> View) = publish(change(view))

    /** The code typed on the screen; taken once by the handshake. Six digits only. */
    fun submitCode(typed: String) {
        val digits = typed.trim()
        if (digits.length == 6 && digits.all { it in '0'..'9' }) {
            code = digits
            update { it.copy(wantsCode = false) }
        }
    }

    /** The person pressed Stop; the share reads it through [isStopRequested]. */
    fun requestStop() {
        stopped = true
    }

    val isStopRequested: Boolean get() = stopped

    /** A new share starts: no code or Stop from an earlier one may carry over. */
    internal fun begin(receiver: String, sound: Boolean) {
        code = null
        stopped = false
        publish(View(Phase.CONNECTING, "Connecting to $receiver...", receiver, false, sound))
    }

    internal fun finish(status: String) {
        code = null
        publish(View(Phase.IDLE, status))
    }

    /** The handshake's view of the person at the phone. */
    internal val control = object : ShareControl {
        override fun isStopped() = stopped

        override fun requestCode() {
            code = null
            update { it.copy(wantsCode = true, phase = Phase.WAITING) }
        }

        override fun takeCode(): String? = code?.also { code = null }

        override fun status(text: String) = update { it.copy(status = text, phase = if (it.phase == Phase.CONNECTING) Phase.WAITING else it.phase) }
    }
}
