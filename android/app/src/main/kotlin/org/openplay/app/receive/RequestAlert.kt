package org.openplay.app.receive

import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId

/**
 * What a page of the app other than the receiving one says while a request to
 * cast waits for Allow or Deny, which only the receiving page asks. It offers
 * to show that page, or Deny: there is no Allow here.
 */
data class RequestAlert(val connection: Long, val prompt: PromptId, val senderName: String) {
    val message: String get() = "$senderName\n\n$NOTE"

    companion object {
        const val TITLE = "A device is asking to cast"
        const val NOTE = "The name is chosen by the sender. Show the request to answer it; that closes this page."
        const val SHOW = "Show request"
        const val DENY = "Deny"

        /** The alert to show for [state], or null: nothing is waiting for Allow. */
        fun of(state: ReceiverController.State): RequestAlert? = of((state as? ReceiverController.State.Running)?.status)

        fun of(status: GateStatus?): RequestAlert? =
            (status as? GateStatus.PendingConsent)?.let { RequestAlert(it.connection, it.prompt, it.senderName) }
    }
}
