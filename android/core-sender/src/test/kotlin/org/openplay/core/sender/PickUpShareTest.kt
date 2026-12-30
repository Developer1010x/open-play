package org.openplay.core.sender

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import org.openplay.core.links.pickup.LinkOpener
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.SignalingMessage

/** Pick Up from a sharing phone, against a scripted computer: the real [AbilityClient] and a fake channel. */
class PickUpShareTest {
    private class Channel(override val label: String) : DataChannel {
        var closed = false
        var busy = false
        override var isOpen = true
        var listener: ((ByteArray) -> Unit)? = null
        val sent = mutableListOf<String>()

        override fun send(message: ByteArray): SendResult = when {
            closed -> SendResult.CLOSED
            busy -> SendResult.BUSY
            else -> SendResult.SENT.also { sent += String(message, Charsets.UTF_8) }
        }

        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
            this.listener = listener
        }

        override fun close() {
            closed = true
        }

        fun arrives(link: String) = listener?.invoke(link.toByteArray())
    }

    private var now = 0L
    private var opens = true
    private val toComputer = mutableListOf<SignalingMessage>()
    private val channels = mutableListOf<Channel>()
    private val closingLater = mutableListOf<DataChannel>()
    private val opened = mutableListOf<String>()
    private lateinit var share: PickUpShare

    private val client = AbilityClient(
        dataChannels = true,
        kinds = setOf(PickUpShare.KIND),
        send = { toComputer += it; true },
        open = { label -> Channel(label).also { it.isOpen = opens; channels += it } },
        listener = object : AbilityClient.Listener {
            override fun onOpen(kind: String, channel: DataChannel) = share.opened(channel)

            override fun onDenied(kind: String, reason: AbilityDenyReason) = share.denied(reason)

            override fun onEnded(kind: String, byComputer: Boolean) = share.ended(byComputer)
        },
        closeAfterComputer = { _, channel -> closingLater += channel },
    )

    init {
        share = PickUpShare(
            clock = { now },
            opener = LinkOpener { opened += it },
            ask = { client.ask(PickUpShare.KIND) },
            giveUp = { client.stop(PickUpShare.KIND) },
            onChange = {},
        )
    }

    private fun computer(action: AbilityAction) = client.onMessage(AbilityMessage("link", action))

    private fun wire(action: AbilityAction) = SignalingMessage.Ability(AbilityMessage("link", action))

    private fun on(): Channel {
        share.start()
        computer(AbilityAction.Grant)
        return channels.last()
    }

    /** One link from the computer, past its limit of five in ten seconds. */
    private fun Channel.sends(link: String) {
        now += 3_000
        arrives(link)
    }

    @Test
    fun `nothing is asked without a press and nothing opens before the grant`() {
        assertTrue(toComputer.isEmpty())
        share.send("https://example.org/")
        share.start()
        assertEquals(listOf<SignalingMessage>(wire(AbilityAction.Request)), toComputer)
        share.send("https://example.org/")
        share.tick()
        assertTrue(channels.isEmpty())
        assertEquals(PickUpShare.Phase.ASKING, share.view.phase)
        computer(AbilityAction.Grant)
        assertEquals("link", channels.single().label)
        assertEquals(PickUpShare.Phase.ON, share.view.phase)
        assertTrue(channels.single().sent.isEmpty(), "what was typed before is not sent by itself")
    }

    @Test
    fun `a typed link goes out on a press, one message of normalised text`() {
        val channel = on()
        share.send(" HTTPS://Example.org:443/a ")
        assertEquals(listOf("https://example.org/a"), channel.sent)
        assertEquals("Link sent. It opens on the computer only if someone presses Open there.", share.view.note)
        for (bad in listOf("javascript:alert(1)", "file:///etc/passwd", "https://a b/", "")) {
            share.send(bad)
            assertTrue(share.view.note!!.startsWith("This cannot be sent: "), bad)
        }
        for (n in 0 until 5) share.send("https://example.org/$n")
        assertEquals(5, channel.sent.size)
        assertEquals("Too many links in a short time. Wait a few seconds.", share.view.note)
    }

    @Test
    fun `a busy channel keeps the link`() {
        val channel = on()
        channel.busy = true
        share.send("https://example.org/")
        share.tick()
        assertTrue(channel.sent.isEmpty())
        channel.busy = false
        share.tick()
        assertEquals(listOf("https://example.org/"), channel.sent)
    }

    @Test
    fun `Pick Up is not on before the channel is open, and one that never opens ends it`() {
        opens = false
        val channel = on()
        assertEquals(PickUpShare.Phase.OPENING, share.view.phase)
        share.send("https://example.org/")
        share.tick()
        assertTrue(channel.sent.isEmpty())
        channel.isOpen = true
        share.tick()
        assertEquals(PickUpShare.Phase.ON, share.view.phase)
        assertTrue(channel.sent.isEmpty(), "nothing was kept to send by itself")
        share.stop()

        now += PickUpShare.QUIET_AFTER_STOP_MS
        on()
        now += PickUpShare.OPEN_WAIT_MS - 1
        share.tick()
        assertEquals(PickUpShare.Phase.OPENING, share.view.phase)
        now += 1
        share.tick()
        assertEquals(PickUpShare.Phase.OFF, share.view.phase)
        assertEquals("The connection for links did not open. Try again.", share.view.status)
        assertEquals(wire(AbilityAction.Stop), toComputer.last())
        assertTrue(channels.last().closed)
    }

    @Test
    fun `two shares' first links are two different questions`() {
        on().sends("https://example.org/")
        val first = share.view.question
        client.end()
        val other = PickUpShare({ now }, LinkOpener {}, { AbilityClient.AskResult.SENT }, {}, {})
        val channel = Channel("link")
        other.start()
        other.opened(channel)
        channel.arrives("https://example.org/")
        assertEquals(share.view.question, null)
        assertTrue(first != null && other.view.question != null)
        assertTrue(first != other.view.question, "the ids start again with each share, the key does not")
    }

    @Test
    fun `a refusal is said in plain words and opens no channel`() {
        for ((reason, words) in listOf(
            AbilityDenyReason.DENIED to "Pick Up was not allowed on the computer.",
            AbilityDenyReason.BUSY to "The computer is busy with another question. Try again shortly.",
            AbilityDenyReason.UNSUPPORTED to "The computer cannot use Pick Up.",
            AbilityDenyReason.OTHER to "The computer did not allow Pick Up.",
        )) {
            share.start()
            computer(AbilityAction.Deny(reason))
            assertEquals(PickUpShare.Phase.OFF, share.view.phase)
            assertEquals(words, share.view.status)
        }
        computer(AbilityAction.Grant)
        assertTrue(channels.isEmpty(), "a grant nobody is waiting for opens nothing")
    }

    @Test
    fun `a link from the computer waits for Open, and a second is dropped`() {
        val channel = on()
        channel.sends("https://first.example/")
        channel.sends("https://second.example/")
        val offer = share.view.offer!!
        assertEquals("first.example", offer.host)
        assertEquals("Another link was not shown: one is waiting already.", share.view.note)
        assertTrue(opened.isEmpty())
        share.decide(offer.id, true)
        share.decide(offer.id, true)
        assertEquals(listOf("https://first.example/"), opened)
        assertNull(share.view.offer)
    }

    @Test
    fun `a hostile link is refused before any question, and three in a row end Pick Up`() {
        val channel = on()
        val host = List(4) { "a".repeat(63) }.joinToString(".")
        for (bad in listOf("javascript:alert(1)", "https://$host/")) {
            channel.sends(bad)
            assertNull(share.view.offer)
            assertTrue(share.view.note!!.startsWith("A link from the computer was refused: "))
        }
        channel.sends("https://user:pw@example.org/")
        assertNull(share.view.offer)
        assertEquals(PickUpShare.Phase.OFF, share.view.phase)
        assertEquals(wire(AbilityAction.Stop), toComputer.last())
        assertTrue(channel.closed)
    }

    @Test
    fun `three dismissals in a row end Pick Up, and an Open starts the count again`() {
        val channel = on()
        fun answer(open: Boolean) {
            channel.sends("https://example.org/")
            share.decide(share.view.offer!!.id, open)
        }
        answer(false)
        answer(false)
        answer(true)
        answer(false)
        answer(false)
        assertEquals(PickUpShare.Phase.ON, share.view.phase)
        answer(false)
        assertEquals(PickUpShare.Phase.OFF, share.view.phase)
        assertEquals("Pick Up is off: too many links were dismissed.", share.view.status)
        assertEquals(wire(AbilityAction.Stop), toComputer.last())
        assertTrue(channel.closed)
    }

    @Test
    fun `the prompt warns for a one-word name`() {
        on().sends("https://router/")
        assertTrue(share.view.offer!!.localNetworkWarning)
    }

    @Test
    fun `after the computer's stop its close is waited for and the waiting link goes`() {
        val channel = on()
        channel.sends("https://example.org/")
        val id = share.view.offer!!.id
        computer(AbilityAction.Stop)
        assertFalse(channel.closed, "the computer closes first")
        assertEquals(listOf<DataChannel>(channel), closingLater)
        assertEquals("The computer turned Pick Up off.", share.view.status)
        assertNull(share.view.offer)
        share.decide(id, true)
        share.send("https://example.org/")
        assertTrue(opened.isEmpty())
        assertTrue(channel.sent.isEmpty())
    }

    @Test
    fun `a new request waits out the quiet time after a stop, and Cancel drops it`() {
        on()
        share.stop()
        assertEquals(wire(AbilityAction.Stop), toComputer.last())
        assertEquals("", share.view.status)
        val before = toComputer.size
        share.start()
        share.tick()
        assertEquals(before, toComputer.size)
        share.stop()
        now += PickUpShare.QUIET_AFTER_STOP_MS
        share.tick()
        assertEquals(before, toComputer.size, "cancelled before it was asked")
        share.start()
        assertEquals(wire(AbilityAction.Request), toComputer.last())
    }

    @Test
    fun `the end of the share keeps no link`() {
        val channel = on()
        channel.sends("https://example.org/")
        client.end()
        assertNull(share.view.offer)
        assertEquals(PickUpShare.Phase.OFF, share.view.phase)
        assertTrue(channel.closed)
    }
}
