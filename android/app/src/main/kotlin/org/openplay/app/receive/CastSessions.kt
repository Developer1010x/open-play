package org.openplay.app.receive

import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.SignalingMessage
import java.io.Closeable

/**
 * The media of every sender on screen, and when it is made and freed (#188).
 * Pure Kotlin with the media engine and libwebrtc behind small interfaces, so
 * the lifecycle is unit-tested on a desktop JVM (`CastSessionsTest`);
 * [ReceiverController] gives it the real `MediaEngine` and `ReceiverMedia`.
 *
 * - A sender's media is made when the gate lets it in ([admittedChanged]) and
 *   only then; [onMessage] drops anything for a connection that has none.
 * - It is freed on every way out: the sender's `session_end`, the person's End,
 *   the connection closing ([onSessionEnded], from `ReceiverSession`), the media
 *   failing ([MediaEvents.onFailed]: the session is ended), or the media path
 *   staying down for [CastStatus.INTERRUPTED_GRACE_MS] (ended too).
 * - The engine (libwebrtc's factory and GL context) exists only while at least
 *   one cast does: made with the first, handed to [closeEngine] after the last.
 *
 * Nothing here can let a sender in or keep one in: it only ever ends sessions.
 * Thread-safe: every method takes the one lock; callbacks run outside it.
 */
class CastSessions<E : Any>(
    private val openEngine: () -> E,
    private val closeEngine: (E) -> Unit,
    private val openMedia: (E, ConnectionId, MediaEvents) -> CastMedia,
    private val endSession: (ConnectionId) -> Unit,
    private val schedule: (Long, () -> Unit) -> Cancellable,
    private val onChange: () -> Unit = {},
    private val log: (String) -> Unit = {},
) {
    /** One sender's media, as the app drives it. */
    interface CastMedia : Closeable {
        fun onMessage(message: SignalingMessage)
    }

    /** What the media says about itself; any thread. */
    interface MediaEvents {
        fun onConnected()

        fun onFirstFrame()

        fun onDisconnected()

        fun onFailed()
    }

    /** A scheduled call that can be called off: the grace timer of an interrupted cast. */
    fun interface Cancellable {
        fun cancel()
    }

    /** A cast on screen. */
    data class Cast(val connection: ConnectionId, val sender: String, val phase: CastPhase)

    private class Entry(val sender: String, val media: CastMedia) {
        var phase = CastPhase.CONNECTING
        var framed = false
        var grace: Cancellable? = null
    }

    private val lock = Any()
    private val entries = LinkedHashMap<ConnectionId, Entry>()
    private var engine: E? = null

    /** The casts on screen, in the order they were let in. */
    val casts: List<Cast>
        get() = synchronized(lock) { entries.map { (c, e) -> Cast(c, e.sender, e.phase) } }

    /** The engine while a cast exists, for the view's GL context. */
    val currentEngine: E? get() = synchronized(lock) { engine }

    /** The gate's senders on screen changed: make media for each new one. */
    fun admittedChanged(admitted: List<Admitted>) {
        val made = ArrayList<ConnectionId>()
        synchronized(lock) {
            for (sender in admitted) {
                if (sender.connection in entries) continue
                val e = engine ?: openEngine().also { engine = it }
                val media = openMedia(e, sender.connection, events(sender.connection))
                entries[sender.connection] = Entry(sender.displayName, media)
                made += sender.connection
            }
        }
        if (made.isNotEmpty()) {
            log("cast media made for ${made.size} sender(s)")
            onChange()
        }
    }

    /** A message from a sender let in that is the media's (SDP, ICE). */
    fun onMessage(connection: ConnectionId, message: SignalingMessage) {
        val media = synchronized(lock) { entries[connection]?.media } ?: return
        media.onMessage(message)
    }

    /** The sender left the screen, by any route: free its media, and the engine after the last. */
    fun onSessionEnded(connection: ConnectionId) {
        val entry: Entry
        var idle: E? = null
        synchronized(lock) {
            entry = entries.remove(connection) ?: return
            entry.grace?.cancel()
            if (entries.isEmpty()) {
                idle = engine
                engine = null
            }
        }
        try {
            entry.media.close()
        } catch (e: Exception) {
            log("cast media close: ${e.javaClass.simpleName}")
        }
        log("cast media freed" + if (idle != null) ", engine freed" else "")
        onChange()
        idle?.let(closeEngine)
    }

    /** Frees everything, as when the receiver stops. */
    fun closeAll() {
        for (c in synchronized(lock) { entries.keys.toList() }) onSessionEnded(c)
    }

    private fun events(connection: ConnectionId) = object : MediaEvents {
        override fun onConnected() = update(connection) { e ->
            e.grace?.cancel()
            e.grace = null
            e.phase = if (e.framed) CastPhase.LIVE else CastPhase.CONNECTING
        }

        override fun onFirstFrame() = update(connection) { e ->
            e.framed = true
            e.grace?.cancel()
            e.grace = null
            e.phase = CastPhase.LIVE
        }

        override fun onDisconnected() = update(connection) { e ->
            if (e.grace == null) {
                e.phase = CastPhase.INTERRUPTED
                e.grace = schedule(CastStatus.INTERRUPTED_GRACE_MS) {
                    val still = synchronized(lock) { entries[connection]?.phase == CastPhase.INTERRUPTED }
                    if (still) {
                        log("cast media path did not come back; ending the session")
                        endSession(connection)
                    }
                }
            }
        }

        override fun onFailed() {
            if (synchronized(lock) { connection in entries }) {
                log("cast media cannot go on; ending the session")
                endSession(connection)
            }
        }
    }

    private fun update(connection: ConnectionId, change: (Entry) -> Unit) {
        val changed = synchronized(lock) {
            val e = entries[connection] ?: return
            val before = e.phase
            change(e)
            e.phase != before
        }
        if (changed) onChange()
    }
}
