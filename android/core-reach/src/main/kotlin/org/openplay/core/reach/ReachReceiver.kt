package org.openplay.core.reach

import org.openplay.core.net.FedStream
import org.openplay.core.protocol.ConnectionId
import java.io.InputStream
import java.io.OutputStream

/**
 * The receiver's Reach switch, which the app's receiver uses (`ReachControl` in
 * `crates/apps/openplay-receiver/src/net/reach.rs`). Off when made, and nothing
 * is kept: a new receiver starts with Reach off.
 *
 * On, it tells the gate, holds one [ReachPlace] at the relay the user typed and
 * hands each sender to the signaling server. Off, it tells the gate (which
 * refuses every relayed request still waiting), gives up the ID, forgets the
 * STUN server and closes the pipes. A cast already let in through the relay
 * carries on, as on the desktop.
 *
 * [turnOn], [turnOff] and [close] use the network: never call them on Android's
 * main thread.
 */
class ReachReceiver(
    /** `SignalingServer::feed`. */
    private val feed: (FedStream) -> Boolean,
    /** `ReceiverSession.setReach`. */
    private val gateReach: (Boolean) -> Unit,
    /** The connections on screen that came through a relay. */
    private val casts: () -> Set<ConnectionId>,
    /** No room for one more sender. */
    private val isFull: () -> Boolean,
    /** Told every change of [view], on any thread. */
    private val onView: (ReachView) -> Unit = {},
    private val timing: ReachTiming = ReachTiming(),
    private val log: (String) -> Unit = {},
    /** How long the gate has to say its "no" before the pipes are cut. */
    private val offGraceMs: Long = 2_000,
    private val clientFor: (RelayAddress) -> ReachClient = { ReachClient(it) },
) : AutoCloseable {
    private val lock = Any()
    private var place: ReachPlace? = null
    private val pipes = LinkedHashSet<Tracked>()

    /** Counts the runs, so that a place given up cannot write over the one after it. */
    @Volatile
    private var run = 0

    @Volatile
    private var stun: String? = null

    /** What the screen shows. */
    @Volatile
    var view: ReachView = ReachView.Off
        private set

    val isOn: Boolean get() = synchronized(lock) { place != null }

    fun turnOn(settings: ReachSettings) {
        synchronized(lock) {
            place?.close()
            val mine = ++run
            gateReach(true)
            stun = settings.stun
            publish(mine, ReachView.Connecting)
            place = ReachPlace(clientFor(settings.relay), ::hand, casts, isFull, { publish(mine, it) }, timing, log).start()
        }
    }

    fun turnOff() {
        val open: List<Tracked>
        synchronized(lock) {
            val running = place ?: return
            place = null
            run++
            // The gate first: from here on nothing from the relay gets a prompt.
            gateReach(false)
            stun = null
            running.close()
            open = synchronized(pipes) { pipes.toList() }
        }
        view = ReachView.Off
        onView(ReachView.Off)
        if (open.isEmpty()) return
        Thread({
            try {
                Thread.sleep(offGraceMs)
            } catch (_: InterruptedException) {
            }
            // A cast which was let in keeps its connection; we cannot tell its pipe from
            // the others, which the gate and the server's own limits close instead.
            if (casts().isEmpty()) open.forEach { it.abort() }
        }, "openplay-reach-off").apply { isDaemon = true }.start()
    }

    /** As [turnOff], and cuts every pipe at once: for when the receiver stops. */
    override fun close() {
        turnOff()
        synchronized(pipes) { pipes.toList() }.forEach { it.abort() }
    }

    /**
     * The ICE servers for one sender's media. A sender on this network never gets
     * one: a STUN server would learn that a cast is going on.
     */
    fun iceServers(viaRelay: Boolean): List<String> = if (viaRelay) listOfNotNull(stun) else emptyList()

    private fun publish(mine: Int, next: ReachView) {
        if (mine != run) return
        // The place gave up by itself (the signaling server is gone).
        if (next == ReachView.Off) {
            gateReach(false)
            stun = null
        }
        view = next
        onView(next)
    }

    private fun hand(stream: FedStream): Boolean {
        val tracked = Tracked(stream)
        synchronized(pipes) { pipes += tracked }
        return feed(tracked)
    }

    private inner class Tracked(private val stream: FedStream) : FedStream {
        override val inputStream: InputStream get() = stream.inputStream
        override val outputStream: OutputStream get() = stream.outputStream

        override fun abort() {
            synchronized(pipes) { pipes -= this }
            stream.abort()
        }
    }
}
