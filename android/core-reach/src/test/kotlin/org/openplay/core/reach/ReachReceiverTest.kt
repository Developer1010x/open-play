package org.openplay.core.reach

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** The receiver's switch against a scripted relay. The real gate and relay are in RustRelayInteropTest. */
class ReachReceiverTest {
    private val gate = LinkedBlockingQueue<Boolean>()
    private val views = LinkedBlockingQueue<ReachView>()

    private fun receiver(timing: ReachTiming = ReachTiming(firstMs = 60_000, maxMs = 60_000)) =
        ReachReceiver({ false }, { gate += it }, { emptySet() }, { false }, { views += it }, timing)

    private inline fun <reified T : ReachView> next(): T =
        generateSequence { views.poll(10, TimeUnit.SECONDS) ?: error("no ${T::class.simpleName}") }.filterIsInstance<T>().first()

    private fun parkedRelay(closed: LinkedBlockingQueue<Boolean>) = FakeRelay {
        text("""{"parked":{"id":"01AB-01CD-01H","ttl_secs":900}}""")
        // The client's goodbye, or the end of its socket.
        while (input.read() >= 0) Unit
        closed += true
    }

    @Test
    fun `off when made, and no ICE server for anyone`() {
        receiver().use {
            assertFalse(it.isOn)
            assertEquals(ReachView.Off, it.view)
            assertEquals(emptyList<String>(), it.iceServers(viaRelay = true))
            assertEquals(emptyList<String>(), it.iceServers(viaRelay = false))
            assertTrue(gate.isEmpty())
        }
    }

    @Test
    fun `on shows an ID and STUN only for a relayed sender, off gives up the place and forgets both`() {
        val closed = LinkedBlockingQueue<Boolean>()
        parkedRelay(closed).use { relay ->
            receiver().use {
                it.turnOn(ReachSettings.parse(relay.address.toText(), "stun.example.org"))
                assertEquals(true, gate.poll(5, TimeUnit.SECONDS))
                assertEquals("01AB-01CD-01H", next<ReachView.Ready>().id.toText())
                assertEquals(listOf("stun:stun.example.org:3478"), it.iceServers(viaRelay = true))
                assertEquals(emptyList<String>(), it.iceServers(viaRelay = false), "a cast on this network has no ICE server")

                it.turnOff()
                assertEquals(false, gate.poll(5, TimeUnit.SECONDS))
                assertEquals(true, closed.poll(10, TimeUnit.SECONDS), "the place at the relay is given up")
                assertEquals(ReachView.Off, it.view)
                assertEquals(emptyList<String>(), it.iceServers(viaRelay = true))
            }
        }
    }

    @Test
    fun `a relay which goes away takes the ID off the screen`() {
        FakeRelay { text("""{"parked":{"id":"01AB-01CD-01H","ttl_secs":900}}""") }.use { relay ->
            receiver().use {
                it.turnOn(ReachSettings.parse(relay.address.toText(), ""))
                next<ReachView.Ready>()
                assertEquals(ReachError.CLOSED.message(null), next<ReachView.Pause>().why)
                assertEquals(emptyList<String>(), it.iceServers(viaRelay = true), "no STUN server unless typed")
            }
        }
    }

    @Test
    fun `a fault of our own is waited out and the next ID asked for`() {
        val twice: FakeRelay.Peer.() -> Unit = {
            text("""{"parked":{"id":"01AB-01CD-01H","ttl_secs":900}}""")
            text("""{"paired":true}""")
        }
        var fed = 0
        FakeRelay(twice).use { relay ->
            ReachReceiver(
                { if (fed++ == 0) throw IllegalStateException("a bug") else false },
                { gate += it },
                { emptySet() },
                { false },
                { views += it },
                ReachTiming(firstMs = 50, maxMs = 50),
            ).use {
                it.turnOn(ReachSettings.parse(relay.address.toText(), ""))
                assertEquals(ReachError.CLOSED.message(null), next<ReachView.Pause>().why)
                next<ReachView.Connecting>()
            }
        }
    }

    @Test
    fun `text from the relay never reaches the screen`() {
        FakeRelay { text("""{"parked":{"id":"<b>pwned</b>","ttl_secs":900}}""") }.use { relay ->
            receiver().use {
                it.turnOn(ReachSettings.parse(relay.address.toText(), ""))
                assertEquals(ReachError.PROTOCOL.message(null), next<ReachView.Pause>().why)
            }
        }
    }
}
