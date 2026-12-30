package org.openplay.core.captions

import java.io.IOException
import java.util.concurrent.atomic.AtomicLong

/** The writing end of the pipe the recogniser reads its audio from. */
interface PcmPipe {
    /**
     * Waits up to [timeoutMs] until a chunk of [CHUNK_BYTES] can be written without
     * blocking, or the pipe is broken (then [write] says so).
     */
    fun writable(timeoutMs: Int): Boolean

    /** Writes all of [bytes] ([CHUNK_BYTES] at most). Throws [IOException] once nothing reads. */
    fun write(bytes: ByteArray)

    fun close()

    companion object {
        /** A pipe takes this much at once without blocking when it says it is writable (Linux `PIPE_BUF`). */
        const val CHUNK_BYTES = 4096
    }
}

/**
 * One listening session's pipe, counting what it took. A pipe nobody reads takes
 * [capacity] bytes and then no more, so only clearly more than that shows that
 * the recogniser read the sound.
 */
class FedPipe(private val pipe: PcmPipe, private val capacity: Int) : PcmPipe by pipe {
    private val written = AtomicLong()

    /** Whether it took more than one and a half times what it holds. Any thread. */
    val fed: Boolean get() = written.get() > capacity + capacity / 2

    override fun write(bytes: ByteArray) {
        pipe.write(bytes)
        written.addAndGet(bytes.size.toLong())
    }
}

/** Why [pumpAudio] returned. */
enum class PumpEnd {
    /** Told to stop, or captions went off. */
    STOPPED,

    /** Audio was waiting and the recogniser took none for the whole stall time. */
    STALLED,

    /** Nothing reads the pipe any more: the listening session is over. */
    BROKEN,
}

/**
 * Moves the cast's queued sound into [pipe] until [stopped], on a thread of the
 * caller's own. It never blocks in a write, so it always notices [stopped]; a
 * recogniser that reads nothing costs only dropped samples in [captions]' queue.
 * Closes [pipe] before returning.
 */
fun pumpAudio(
    captions: LiveCaptions,
    pipe: PcmPipe,
    stopped: () -> Boolean,
    stallMs: Long = 15_000,
    clockMs: () -> Long = { System.nanoTime() / 1_000_000 },
    waitMs: Int = 100,
): PumpEnd {
    try {
        var movedAt = clockMs()
        while (!stopped()) {
            if (!pipe.writable(waitMs)) {
                if (clockMs() - movedAt >= stallMs) return PumpEnd.STALLED
                continue
            }
            val pcm = captions.nextPcm(PcmPipe.CHUNK_BYTES / 2, waitMs.toLong()) ?: break
            if (stopped()) break
            if (pcm.isNotEmpty()) pipe.write(pcm)
            movedAt = clockMs()
        }
        return PumpEnd.STOPPED
    } catch (_: IOException) {
        return PumpEnd.BROKEN
    } finally {
        pipe.close()
    }
}
