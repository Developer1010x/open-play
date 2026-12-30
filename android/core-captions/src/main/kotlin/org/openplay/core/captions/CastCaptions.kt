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
        const val HEADER_ON = "● Captions on: automatic captions, may be wrong"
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
    private var captions: LiveCaptions? = null

    var view = CaptionsView()
        private set

    /** The cast now on screen, `null` for none. Another cast starts with captions off. */
    fun follow(shown: Long?) {
        if (shown == cast) return
        off()
        cast = shown
    }

    /** The switch: off if on; else on, unless [unavailable] (from [captionsUnavailable]) says why not. */
    fun toggle(unavailable: Notice?) {
        if (view.phase != Phase.OFF) return off()
        val on = cast ?: return
        lateinit var mine: LiveCaptions
        mine = LiveCaptions(backend(), { phase, notice, lines -> show(mine, CaptionsView(phase, notice, lines)) }, clock)
        captions = mine
        mine.turnOn(unavailable)
        // The recogniser may refuse while it is being started.
        if (captions === mine && mine.phaseNow != Phase.OFF) audio.listen(on, mine)
    }

    /** Captions off: the tap taken away, the recogniser let go, every word forgotten. */
    fun off() {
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

    /** About once a second while on: old lines go. */
    fun tick() {
        captions?.tick()
    }

    private fun show(from: LiveCaptions, next: CaptionsView) {
        if (captions !== from) return
        if (next.phase == Phase.OFF) {
            // Refused or given up: keep only the notice.
            captions = null
            cast?.let { audio.listen(it, null) }
        }
        if (next != view) {
            view = next
            changed(next)
        }
    }
}
