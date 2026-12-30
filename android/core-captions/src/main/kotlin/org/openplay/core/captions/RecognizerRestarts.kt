package org.openplay.core.captions

/**
 * What to do when one listening session of the recogniser is over. Without a
 * segmented session the recogniser stops after each sentence, so the app's
 * adapter starts it again; this keeps a recogniser that does not work from being
 * restarted for ever. Times are milliseconds from any steady clock.
 *
 * The numbers are `SpeechRecognizer.ERROR_*` of the SDK (this module has no
 * Android classes; the app has a test that they are the same).
 */
class RecognizerRestarts {
    sealed interface Next {
        data class Again(val delayMs: Long) : Next

        data class GiveUp(val why: Notice) : Next
    }

    private var startedAt = 0L
    private var faults = 0
    private var quick = 0
    private var unfed = 0

    fun started(nowMs: Long) {
        startedAt = nowMs
    }

    /** Words came: the recogniser works. */
    fun heard() {
        faults = 0
        quick = 0
    }

    /** `onResults`: the sentence is over. */
    fun results(): Next {
        heard()
        return Next.Again(AFTER_RESULTS_MS)
    }

    /**
     * What becomes of [next] once it is known whether the session just over was
     * [fed] ([FedPipe.fed]). A recogniser that ignores the pipe can still return
     * words and end slowly, so neither counts: a run of [MAX_UNFED] sessions that
     * took none of the sound gives up.
     */
    fun judge(next: Next, fed: Boolean): Next {
        unfed = if (fed) 0 else unfed + 1
        return if (next is Next.Again && unfed >= MAX_UNFED) Next.GiveUp(Notice.NOT_LISTENING) else next
    }

    /** `onError`. */
    fun error(code: Int, nowMs: Long): Next = when (code) {
        ERROR_INSUFFICIENT_PERMISSIONS -> Next.GiveUp(Notice.PERMISSION_NEEDED)
        ERROR_LANGUAGE_NOT_SUPPORTED, ERROR_LANGUAGE_UNAVAILABLE -> Next.GiveUp(Notice.NO_LANGUAGE)
        // An on-device recogniser has no use for a network or a server: one that
        // asks for it is not tried again.
        ERROR_NETWORK_TIMEOUT, ERROR_NETWORK, ERROR_SERVER -> Next.GiveUp(Notice.RECOGNITION_PROBLEM)
        // Nothing was said. Normal in a quiet cast, unless it keeps coming at once.
        ERROR_SPEECH_TIMEOUT, ERROR_NO_MATCH -> {
            faults = 0
            quick = if (nowMs - startedAt < QUICK_MS) quick + 1 else 0
            if (quick >= MAX_QUICK) Next.GiveUp(Notice.RECOGNITION_PROBLEM) else Next.Again(AFTER_RESULTS_MS)
        }
        else -> {
            faults++
            if (faults >= MAX_FAULTS) Next.GiveUp(Notice.RECOGNITION_PROBLEM) else Next.Again(AFTER_FAULT_MS)
        }
    }

    companion object {
        const val ERROR_NETWORK_TIMEOUT = 1
        const val ERROR_NETWORK = 2
        const val ERROR_SERVER = 4
        const val ERROR_SPEECH_TIMEOUT = 6
        const val ERROR_NO_MATCH = 7
        const val ERROR_INSUFFICIENT_PERMISSIONS = 9
        const val ERROR_LANGUAGE_NOT_SUPPORTED = 12
        const val ERROR_LANGUAGE_UNAVAILABLE = 13

        const val AFTER_RESULTS_MS = 100L
        const val AFTER_FAULT_MS = 500L
        const val QUICK_MS = 1_000L
        const val MAX_QUICK = 5
        const val MAX_FAULTS = 3
        const val MAX_UNFED = 6
    }
}
