package org.openplay.core.captions

/** Where the app taps one cast's decoded sound. */
fun interface CastAudio {
    /** Hands the sound of [cast] to [to] from now on, or to nobody when [to] is `null`. */
    fun listen(cast: Long, to: LiveCaptions?)
}

/** What the screen draws of the captions. [toString] holds no words. */
data class CaptionsView(
    val phase: Phase = Phase.OFF,
    val notice: Notice? = null,
    val lines: List<String> = emptyList(),
) {
    /** The line over the words while captions are not off: the sign that they are on. */
    val header: String?
        get() = when (phase) {
            Phase.OFF -> null
            Phase.STARTING -> HEADER_STARTING
            Phase.ON -> HEADER_ON
        }

    override fun toString() = "CaptionsView($phase, $notice, <${lines.size} lines>)"

    companion object {
        const val HEADER_STARTING = "● Captions starting: automatic captions, may be wrong"
        const val HEADER_ON = "● Captions on: automatic captions by this device's speech recognition, may be wrong"
    }
}

/**
 * The receiver's captions switch, for the cast on screen. Off until the person
 * turns it on, and off again for every other cast: nothing is remembered. The
 * sound is tapped and a recogniser made only while it is on. Call it on one
 * thread (the app's main thread).
 */
class CastCaptions(
    private val audio: CastAudio,
    private val backend: () -> SpeechBackend,
    private val changed: (CaptionsView) -> Unit,
    private val clock: () -> Long = System::nanoTime,
) {
    private var cast: Long? = null
    /** The cast whose captions the person has on, kept while its picture is hidden. */
    private var wanted: Long? = null
    private var captions: LiveCaptions? = null

    var view = CaptionsView()
        private set

    /**
     * The cast whose picture is on screen, `null` while none is shown: captions
     * then pause, with nothing tapped or recognised, and come back with the same
     * cast's picture unless [unavailable] says why not by then. Another cast
     * starts with captions off.
     */
    fun follow(shown: Long?, unavailable: () -> Notice? = { null }) {
        if (shown == cast) return
        stop()
        cast = shown
        if (shown == null) return
        if (shown == wanted) start(shown, unavailable()) else wanted = null
    }

    /** The screen is left: captions off, and nothing comes back by itself. */
    fun leave() {
        off()
        cast = null
    }

    /** The switch: off if on; else on, unless [unavailable] (from [captionsUnavailable]) says why not. */
    fun toggle(unavailable: Notice?) {
        if (view.phase != Phase.OFF) return off()
        val on = cast ?: return
        wanted = on
        start(on, unavailable)
    }

    private fun start(on: Long, unavailable: Notice?) {
        lateinit var mine: LiveCaptions
        mine = LiveCaptions(backend(), { phase, notice, lines -> show(mine, CaptionsView(phase, notice, lines)) }, clock)
        captions = mine
        mine.turnOn(unavailable)
        // The recogniser may refuse while it is being started.
        if (captions === mine && mine.phaseNow != Phase.OFF) audio.listen(on, mine)
    }

    /** Captions off: the tap taken away, the recogniser let go, every word forgotten. */
    fun off() {
        wanted = null
        stop()
    }

    private fun stop() {
        val gone = captions
        captions = null
        if (gone != null) {
            cast?.let { audio.listen(it, null) }
            gone.turnOff()
        }
        if (view != CaptionsView()) {
            view = CaptionsView()
            changed(view)
        }
    }

    /**
     * About once a second while on: old lines go. Captions go off if the app has
     * been given the microphone meanwhile ([captionsUnavailable] says why).
     */
    fun tick(microphoneAllowed: Boolean = false) {
        if (microphoneAllowed) {
            captions?.onRecognizerGone(problem = true, why = Notice.MICROPHONE_ALLOWED)
        } else {
            captions?.tick()
        }
    }

    private fun show(from: LiveCaptions, next: CaptionsView) {
        if (captions !== from) return
        if (next.phase == Phase.OFF) {
            // Refused or given up: keep only the notice.
            captions = null
            wanted = null
            cast?.let { audio.listen(it, null) }
        }
        if (next != view) {
            view = next
            changed(next)
        }
    }
}
