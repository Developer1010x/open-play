package org.openplay.app.receive

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.SignalingMessage

/** The cast lifecycle with a fake engine and fake media, on a desktop JVM. */
class CastSessionsTest {
    private class Engine(val id: Int) {
        var closed = false
    }

    private inner class Media(val connection: Long, val events: CastSessions.MediaEvents) : CastSessions.CastMedia {
        val got = mutableListOf<SignalingMessage>()
        var closed = false

        override fun onMessage(message: SignalingMessage) {
            got += message
        }

        override fun close() {
            closed = true
        }
    }

    private var engines = 0
    private val made = mutableListOf<Engine>()
    private val medias = mutableListOf<Media>()
    private val ended = mutableListOf<Long>()
    private val timers = mutableListOf<Pair<Long, () -> Unit>>()
    private val cancelled = mutableListOf<Int>()
    private var changes = 0
    private var noDirect = 0

    private val sessions = CastSessions(
        openEngine = { Engine(++engines).also { made += it } },
        closeEngine = { it.closed = true },
        openMedia = { _, s, events -> Media(s.connection, events).also { medias += it } },
        onNoDirect = { noDirect++ },
        endSession = { ended += it },
        schedule = { ms, action ->
            val i = timers.size
            timers += ms to action
            CastSessions.Cancellable { cancelled += i }
        },
        onChange = { changes++ },
    )

    private fun sender(c: Long, name: String = "Laptop") = Admitted(c, name, 30u, false, viaRelay = false)

    private fun relayed(c: Long) = Admitted(c, "Far", 30u, false, viaRelay = true)

    @Test
    fun `a sender from the relay has 40 seconds to reach us directly, one on this network has no limit`() {
        sessions.admittedChanged(listOf(sender(1)))
        assertTrue(timers.isEmpty())
        sessions.admittedChanged(listOf(sender(1), relayed(2)))
        assertEquals(listOf(40_000L), timers.map { it.first })
        timers[0].second()
        assertEquals(listOf(2L), ended)
        assertEquals(1, noDirect)
    }

    @Test
    fun `a relayed cast that connects in time keeps running`() {
        sessions.admittedChanged(listOf(relayed(2)))
        medias[0].events.onConnected()
        assertEquals(listOf(0), cancelled)
        timers[0].second() // a timer that fired although called off
        assertTrue(ended.isEmpty())
        assertEquals(0, noDirect)
    }

    @Test
    fun `no way found is said of a relayed connection only, not of another fault`() {
        sessions.admittedChanged(listOf(sender(1), relayed(2), relayed(3)))
        medias[0].events.onFailed("connection failed")
        assertEquals(0, noDirect)
        medias[1].events.onFailed("answer refused: no H.264")
        assertEquals(0, noDirect)
        medias[2].events.onFailed("connection failed")
        assertEquals(1, noDirect)
        assertEquals(listOf(1L, 2L, 3L), ended)
    }

    @Test
    fun `media is made only when the gate lets a sender in, with one engine`() {
        sessions.onMessage(1, SignalingMessage.SdpOffer("v=0"))
        assertTrue(medias.isEmpty(), "nothing made for a sender not let in")
        assertNull(sessions.currentEngine)

        sessions.admittedChanged(listOf(sender(1)))
        sessions.admittedChanged(listOf(sender(1)))
        assertEquals(1, medias.size, "one media per sender")
        assertEquals(1, made.size)
        sessions.onMessage(1, SignalingMessage.SdpOffer("v=0"))
        sessions.onMessage(2, SignalingMessage.SdpOffer("v=1"))
        assertEquals(listOf<SignalingMessage>(SignalingMessage.SdpOffer("v=0")), medias[0].got)
        assertEquals(listOf(CastSessions.Cast(1, "Laptop", CastPhase.CONNECTING)), sessions.casts)
    }

    @Test
    fun `the end of a session frees its media, then the engine after the last`() {
        sessions.admittedChanged(listOf(sender(1), sender(2, "Desk")))
        assertEquals(1, made.size, "two casts share one engine")
        sessions.onSessionEnded(1)
        assertTrue(medias[0].closed)
        assertFalse(medias[1].closed)
        assertFalse(made[0].closed, "the engine stays while a cast is left")
        sessions.onSessionEnded(2)
        assertTrue(medias[1].closed)
        assertTrue(made[0].closed, "the engine is freed with the last cast")
        assertNull(sessions.currentEngine)
        assertTrue(sessions.casts.isEmpty())
        sessions.onSessionEnded(2)
        sessions.onMessage(2, SignalingMessage.SdpOffer("late"))
        assertTrue(medias[1].got.isEmpty(), "nothing reaches freed media")

        sessions.admittedChanged(listOf(sender(3)))
        assertEquals(2, made.size, "a new cast gets a new engine")
    }

    @Test
    fun `first frame makes the cast live`() {
        sessions.admittedChanged(listOf(sender(1)))
        medias[0].events.onConnected()
        assertEquals(CastPhase.CONNECTING, sessions.casts[0].phase, "connected but no frame yet")
        medias[0].events.onFirstFrame()
        assertEquals(CastPhase.LIVE, sessions.casts[0].phase)
    }

    @Test
    fun `failed media ends the session`() {
        sessions.admittedChanged(listOf(sender(1)))
        medias[0].events.onFailed()
        assertEquals(listOf(1L), ended)
        sessions.onSessionEnded(1)
        medias[0].events.onFailed()
        assertEquals(listOf(1L), ended, "nothing more for a cast already gone")
    }

    @Test
    fun `an interrupted path ends the session after the grace unless it comes back`() {
        sessions.admittedChanged(listOf(sender(1), sender(2)))
        medias[0].events.onFirstFrame()
        medias[0].events.onDisconnected()
        assertEquals(CastPhase.INTERRUPTED, sessions.casts[0].phase)
        assertEquals(CastStatus.INTERRUPTED_GRACE_MS, timers.single().first)
        medias[0].events.onDisconnected()
        assertEquals(1, timers.size, "one timer per interruption")
        timers[0].second()
        assertEquals(listOf(1L), ended)

        medias[1].events.onFirstFrame()
        medias[1].events.onDisconnected()
        medias[1].events.onConnected()
        assertEquals(CastPhase.LIVE, sessions.casts[1].phase)
        assertEquals(listOf(1), cancelled, "the timer is cancelled when the path comes back")
        timers[1].second()
        assertEquals(listOf(1L), ended, "a late timer does not end a cast that came back")
    }

    @Test
    fun `ending a session cancels its grace timer`() {
        sessions.admittedChanged(listOf(sender(1)))
        medias[0].events.onDisconnected()
        sessions.onSessionEnded(1)
        assertEquals(listOf(0), cancelled)
    }

    @Test
    fun `closeAll frees every cast and the engine`() {
        sessions.admittedChanged(listOf(sender(1), sender(2)))
        sessions.closeAll()
        assertTrue(medias.all { it.closed })
        assertTrue(made.single().closed)
        assertTrue(changes > 0)
    }
}
