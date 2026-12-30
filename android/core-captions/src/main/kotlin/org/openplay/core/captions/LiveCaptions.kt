package org.openplay.core.captions

import java.nio.ByteBuffer
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * What the video screen draws for one cast. Called from whichever thread changed
 * it (the audio, recogniser or UI thread): post to the main thread. [lines] are
 * already cleaned by [sanitiseCaption]: draw them as plain text, under a label
 * saying they are automatic captions made on this phone.
 */
fun interface CaptionsDisplay {
    fun show(phase: Phase, notice: Notice?, lines: List<String>)
}

/**
 * The recogniser, as the app implements it with Android's on-device
 * `SpeechRecognizer` (see [captionsUnavailable] and [RecognizerRequest] for the
 * rules it must keep). It reads its audio from [LiveCaptions.nextPcm] on a thread
 * of its own (into the `EXTRA_AUDIO_SOURCE` pipe) and reports text through the
 * [LiveCaptions] methods `onText` and `onRecognizerGone`.
 */
interface SpeechBackend {
    // The adapter is where the recogniser's words first appear (the results
    // Bundle): it must not log, print, store or send them either, only hand them
    // to LiveCaptions.onText.

    /** Starts recognising for [captions]. May be slow; must not block the caller for long. */
    fun start(captions: LiveCaptions)

    /** Stops and lets go of the recogniser. Safe to call twice. */
    fun stop()
}

/**
 * Live captions of one received cast (#194). Off until the person turns them on;
 * nothing is remembered, written, logged or sent, and the text lives in memory
 * only until it is cleared (turned off, [clearAfterNanos] without a new word, or
 * the cast going away, when the screen calls [turnOff]).
 *
 * Threads: [onAudio] runs on WebRTC's audio thread and only converts and copies
 * into a bounded drop-oldest queue (10 s); it never waits for the recogniser.
 * [nextPcm] is for the backend's writer thread. [tick] is for a UI timer.
 */
class LiveCaptions(
    private val backend: SpeechBackend,
    private val display: CaptionsDisplay,
    private val clock: () -> Long = System::nanoTime,
    private val limits: CaptionLimits = CaptionLimits(),
    private val clearAfterNanos: Long = TimeUnit.SECONDS.toNanos(8),
    queueSamples: Int = 10 * Downmix.TARGET_RATE,
) {
    private val lock = ReentrantLock()
    private val audio = lock.newCondition()
    private val queue = AudioQueue(queueSamples)
    private var downmix = Downmix()
    private val committer = Committer()
    private var phase = Phase.OFF
    private var notice: Notice? = null
    private var committed = ""
    private var partial = ""
    private var lines: List<String> = emptyList()
    private var shownAt = 0L

    /**
     * Turns captions on, if [unavailable] (from [captionsUnavailable]) is `null`.
     * Otherwise they stay off with that notice. Returns whether it started.
     */
    fun turnOn(unavailable: Notice?): Boolean {
        val started = lock.withLock {
            if (phase != Phase.OFF) return true
            if (unavailable != null) {
                notice = unavailable
                false
            } else {
                notice = null
                phase = Phase.STARTING
                true
            }
        }
        publish()
        if (started) backend.start(this)
        return started
    }

    /** Turns captions off and forgets every word and every queued sample. */
    fun turnOff() {
        val wasOn = lock.withLock {
            val on = phase != Phase.OFF
            clearLocked()
            phase = Phase.OFF
            notice = null
            audio.signalAll()
            on
        }
        if (wasOn) backend.stop()
        publish()
    }

    /** From `AudioTrackSink.onData`. Cheap, bounded, never throws. Ignored while off. */
    fun onAudio(data: ByteBuffer, bitsPerSample: Int, sampleRate: Int, channels: Int, frames: Int) {
        lock.withLock {
            if (phase == Phase.OFF) return
            val pcm = downmix.convert(data, bitsPerSample, sampleRate, channels, frames)
            if (pcm.isEmpty()) return
            queue.push(pcm)
            audio.signal()
        }
    }

    /**
     * For the backend's writer thread: up to [maxSamples] queued samples as 16 kHz
     * mono 16-bit little-endian PCM, waiting up to [timeoutMs] for some. Empty on
     * timeout, `null` once captions are off (stop writing and close the pipe).
     */
    fun nextPcm(maxSamples: Int, timeoutMs: Long): ByteArray? {
        val samples = lock.withLock {
            var left = TimeUnit.MILLISECONDS.toNanos(timeoutMs)
            while (phase != Phase.OFF && queue.size == 0 && left > 0) left = audio.awaitNanos(left)
            if (phase == Phase.OFF) return null
            queue.pop(maxSamples)
        }
        return toPcm16Le(samples)
    }

    /**
     * From the recogniser: [text] is the current guess for the sentence being said
     * ([final] false, replacing the last guess) or its final words ([final] true).
     * Untrusted: cleaned before it is shown, never logged.
     */
    fun onText(text: String, final: Boolean) {
        lock.withLock {
            if (phase == Phase.OFF) return
            phase = Phase.ON
            if (final) {
                val fresh = committer.commit(text)
                if (fresh.isNotEmpty()) committed = keepTail("$committed $fresh")
                partial = ""
            } else {
                partial = keepTail(text)
            }
            val shown = sanitiseCaption("$committed $partial", limits) ?: emptyList()
            if (shown != lines) {
                lines = shown
                shownAt = clock()
            }
        }
        publish()
    }

    /** From the backend once the recogniser is ready. */
    fun onRecognizerReady() {
        lock.withLock {
            if (phase != Phase.STARTING) return
            phase = Phase.ON
        }
        publish()
    }

    /**
     * The recogniser went away. With [problem] captions go off with the notice [why];
     * without it (the end of one listening session) the backend starts the next one
     * itself.
     */
    fun onRecognizerGone(problem: Boolean, why: Notice = Notice.RECOGNITION_PROBLEM) {
        if (!problem) return
        val wasOn = lock.withLock {
            if (phase == Phase.OFF) return
            clearLocked()
            phase = Phase.OFF
            notice = why
            audio.signalAll()
            true
        }
        if (wasOn) backend.stop()
        publish()
    }

    /** From a UI timer (about once a second): clears the lines once nothing new was said for a while. */
    fun tick() {
        val changed = lock.withLock {
            if (lines.isEmpty() || clock() - shownAt < clearAfterNanos) return
            committed = ""
            partial = ""
            lines = emptyList()
            committer.reset()
            true
        }
        if (changed) publish()
    }

    val phaseNow: Phase get() = lock.withLock { phase }

    /** Samples dropped because the recogniser fell behind, and calls refused as malformed. Numbers only. */
    val dropped: Long get() = lock.withLock { queue.dropped }
    val refused: Long get() = lock.withLock { downmix.refused }

    override fun toString() = lock.withLock { "LiveCaptions($phase, $notice, <${lines.size} lines>)" }

    private fun clearLocked() {
        committed = ""
        partial = ""
        lines = emptyList()
        committer.reset()
        queue.dropOldest(queue.size)
        // A fresh converter, so no part of a sample from before is averaged in later.
        val refusedSoFar = downmix.refused
        downmix = Downmix().also { it.carryRefused(refusedSoFar) }
    }

    private fun publish() {
        val (p, n, l) = lock.withLock { Triple(phase, notice, lines) }
        display.show(p, n, l)
    }

    /** Keeps the newest part of the committed text; the screen shows two lines at most. */
    private fun keepTail(text: String): String {
        val cps = text.codePointCount(0, text.length)
        if (cps <= MAX_COMMITTED_CHARS) return text
        return text.substring(text.offsetByCodePoints(0, cps - MAX_COMMITTED_CHARS))
    }

    private companion object {
        const val MAX_COMMITTED_CHARS = 400
    }
}
