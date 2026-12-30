package org.openplay.core.reach

import org.openplay.core.net.FedStream
import org.openplay.core.protocol.ConnectionId
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The waits between two Reach IDs: `Timing` and `TIMING` in
 * crates/apps/openplay-receiver/src/net/reach.rs. `ReachBackoffFixturesTest`
 * replays `fixtures/reach/backoff.json`.
 */
data class ReachTiming(
    /** After a sender which was let in. */
    val afterCastMs: Long = 2_000,
    /** After the first refusal or fault. It doubles with each further one. */
    val firstMs: Long = 10_000,
    val maxMs: Long = 120_000,
    /** How long to wait for the answer to a prompt before taking the next sender. */
    val settleMs: Long = 120_000,
    /** How often to look if a sender was let in, or a place got free. */
    val pollMs: Long = 250,
)

/**
 * Refusals and faults in a row (reach.rs `Backoff`). An ID works for one
 * sender, and a relay can hand ours to whom it likes; without a growing wait
 * after each refusal it could keep the Allow prompt on screen. The gate's
 * cool-down cannot do this: each relayed sender has an address of its own.
 */
class ReachBackoff {
    private var refusals = 0

    /** The wait before the next ID, after one more refusal or fault. */
    fun next(timing: ReachTiming): Long {
        val delay = if (timing.firstMs > Long.MAX_VALUE shr 10) Long.MAX_VALUE else timing.firstMs shl minOf(refusals, 10)
        if (refusals < Int.MAX_VALUE) refusals++
        return minOf(delay, timing.maxMs)
    }

    /** Forgets the refusals counted so far, so the next wait is the first one again. */
    fun reset() {
        refusals = 0
    }
}

/** What the screen shows about Reach (reach.rs `ReachView`). Never logged: [Ready] holds the ID. */
sealed interface ReachView {
    /** Reach is not running. */
    data object Off : ReachView

    /** Asking the relay for an ID. */
    data object Connecting : ReachView

    /** Give this ID to the person who wants to cast; it lapses at [untilMs] (a [System.nanoTime] / 1e6 clock). */
    class Ready(val id: ReachId, val untilMs: Long) : ReachView {
        override fun toString() = "Ready(id=<hidden>, untilMs=$untilMs)"
    }

    /** The ID was used, and that sender is not let in yet. */
    data object Used : ReachView

    /** The next ID comes at [untilMs]. */
    data class Pause(val why: String, val untilMs: Long) : ReachView

    /** No more room on the screen. */
    data object Full : ReachView
}

/**
 * Reach, the receiver's side (reach.rs `Place`): holds one place at the relay,
 * shows its ID, and hands the sender that brings it to the signaling server
 * with [feed] (`SignalingServer::feed`), where the gate asks for Allow and the
 * code like for anyone, and more (`viaRelay`: nothing remembered, the Reach
 * prompt text). Then it waits for what becomes of that sender before asking for
 * the next ID: [ReachTiming.afterCastMs] after one let in, a doubling wait
 * ([ReachBackoff]) after a refusal, a sender that left or a fault.
 *
 * EXPERIMENTAL, and off until [start]. Runs on a thread of its own; [close]
 * gives up the place. The ID is never logged.
 *
 * Turning Reach on and off in the gate (`ReceiverSession.setReach`) is the
 * caller's job, with [start] and [close].
 */
class ReachPlace(
    private val client: ReachClient,
    /** `SignalingServer::feed`. False means the server is gone, and Reach stops. */
    private val feed: (FedStream) -> Boolean,
    /**
     * The connections on screen now that came through a relay
     * (`ReceiverSession.admitted` where `viaRelay`), as reach.rs counts only
     * relayed casts: a sender from this network let in meanwhile must not cut
     * the wait short.
     */
    private val casts: () -> Set<ConnectionId>,
    /** No room for one more sender: no ID is asked for while this holds. */
    private val isFull: () -> Boolean,
    /** Told every change, on this class's thread. */
    private val onView: (ReachView) -> Unit,
    private val timing: ReachTiming = ReachTiming(),
    private val log: (String) -> Unit = {},
) : AutoCloseable {
    private val stopped = AtomicBoolean(false)

    @Volatile
    private var parked: Parked? = null
    private val thread = Thread(::keep, "openplay-reach-place").apply { isDaemon = true }

    /** Starts the thread that keeps a place at the relay, and returns this. */
    fun start(): ReachPlace {
        thread.start()
        return this
    }

    /** Gives up the place at the relay. A sender already handed over is left to the gate. */
    override fun close() {
        if (!stopped.compareAndSet(false, true)) return
        parked?.close()
        thread.interrupt()
    }

    private fun show(view: ReachView) {
        if (stopped.get() && view != ReachView.Off) return
        try {
            onView(view)
        } catch (e: Exception) {
            log("reach view listener failed: ${e.javaClass.simpleName}")
        }
    }

    private fun now() = System.nanoTime() / 1_000_000

    private fun pause(why: String, ms: Long) {
        show(ReachView.Pause(why, now() + ms))
        Thread.sleep(ms)
    }

    private fun keep() {
        val backoff = ReachBackoff()
        try {
            while (!stopped.get()) {
                val started = now()
                var taken: RelayPipe? = null
                try {
                    // An ID nobody can use would only cost its sender a try.
                    while (isFull()) {
                        show(ReachView.Full)
                        Thread.sleep(timing.pollMs)
                    }
                    show(ReachView.Connecting)
                    val pipe = waitForSender()
                    taken = pipe
                    if (stopped.get()) {
                        pipe.abort()
                        return
                    }
                    show(ReachView.Used)
                    val before = casts()
                    val gone = CountDownLatch(1)
                    if (!feed(Watched(pipe, gone))) {
                        log("The signaling server is gone, so Reach cannot go on")
                        return
                    }
                    if (letIn(before, gone)) {
                        backoff.reset()
                        pause("A sender came in", timing.afterCastMs)
                    } else {
                        pause("The last request was not accepted", backoff.next(timing))
                    }
                } catch (e: ReachException) {
                    if (stopped.get()) return
                    // Nobody came, which is normal. Not so if the relay says it at once.
                    if (e.error == ReachError.EXPIRED && now() - started >= timing.firstMs) {
                        backoff.reset()
                    } else {
                        log("Reach: ${e.error}")
                        pause(e.message.orEmpty(), backoff.next(timing))
                    }
                } catch (e: IOException) {
                    if (stopped.get()) return
                    log("Reach: ${e.javaClass.simpleName}")
                    pause(ReachError.CLOSED.message(null), backoff.next(timing))
                } catch (e: InterruptedException) {
                    throw e
                } catch (e: Exception) {
                    // A fault of our own side. Waited out like the others, so that
                    // neither the thread nor the switch is left dead.
                    if (stopped.get()) return
                    taken?.abort()
                    log("Reach: ${e.javaClass.simpleName}")
                    pause(ReachError.CLOSED.message(null), backoff.next(timing))
                }
            }
        } catch (_: InterruptedException) {
            // close()
        } finally {
            parked?.close()
            show(ReachView.Off)
        }
    }

    /** Parks, shows the ID and waits till somebody brings it, or the ID lapses. */
    private fun waitForSender(): RelayPipe {
        val place = client.park()
        parked = place
        try {
            // close() came while we were parking and saw no place to give up.
            if (stopped.get()) {
                place.close()
                throw ReachException(ReachError.CLOSED)
            }
            show(ReachView.Ready(place.id, now() + place.ttlSecs * 1000))
            // The relay ends it at the TTL. Do not show a dead ID if it forgets to.
            val late = AtomicBoolean(false)
            val watchdog = Thread {
                try {
                    Thread.sleep(place.ttlSecs * 1000 + LATE_MS)
                    late.set(true)
                    place.close()
                } catch (_: InterruptedException) {
                }
            }.apply {
                isDaemon = true
                start()
            }
            try {
                return place.paired()
            } catch (e: ReachException) {
                throw if (late.get()) ReachException(ReachError.EXPIRED) else e
            } finally {
                watchdog.interrupt()
            }
        } finally {
            parked = null
        }
    }

    /**
     * Waits for what becomes of the sender just handed over: true if it is on
     * screen; false if it was refused or left, or the question is still open
     * after [ReachTiming.settleMs].
     */
    private fun letIn(before: Set<ConnectionId>, gone: CountDownLatch): Boolean {
        val newCast = { casts().any { it !in before } }
        val until = now() + timing.settleMs
        while (now() < until) {
            if (newCast()) return true
            if (gone.await(timing.pollMs, TimeUnit.MILLISECONDS)) return newCast()
        }
        return false
    }

    /** The pipe, telling [gone] when the server is done with it (it aborts the stream then). */
    private class Watched(private val pipe: RelayPipe, private val gone: CountDownLatch) : FedStream {
        override val inputStream: InputStream get() = pipe.inputStream
        override val outputStream: OutputStream get() = pipe.outputStream

        override fun abort() {
            try {
                pipe.abort()
            } finally {
                gone.countDown()
            }
        }
    }

    private companion object {
        const val LATE_MS = 5_000L
    }
}
