package org.openplay.core.sender

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.links.DataChannel
import org.openplay.core.links.SendResult
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.SignalingMessage

/** The phone asks; the computer grants, denies or stops; a channel opens only after a grant. */
class AbilityClientTest {
    private class Channel(override val label: String) : DataChannel {
        var closed = false
        override fun send(message: ByteArray) = if (closed) SendResult.CLOSED else SendResult.SENT
        override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {}
        override fun close() {
            closed = true
        }
    }

    private val sent = mutableListOf<SignalingMessage>()
    private val opened = mutableListOf<Channel>()
    private val events = mutableListOf<String>()
    private var openFails = false

    private fun client(dataChannels: Boolean = true) = AbilityClient(
        dataChannels = dataChannels,
        kinds = setOf("input", "camera", "notices"),
        send = { sent += it; true },
        open = { label -> if (openFails) null else Channel(label).also { opened += it } },
        listener = object : AbilityClient.Listener {
            override fun onOpen(kind: String, channel: DataChannel) {
                events += "open $kind"
            }

            override fun onDenied(kind: String, reason: AbilityDenyReason) {
                events += "denied $kind ${reason.wire}"
            }

            override fun onEnded(kind: String, byComputer: Boolean) {
                // The channel is still open when the driver hears of the end.
                events += "ended $kind computer=$byComputer channelOpen=${opened.lastOrNull { it.label == kind }?.closed == false}"
            }
        },
    )

    private fun ability(kind: String, action: AbilityAction) = AbilityMessage(kind, action)

    private fun request(kind: String) = SignalingMessage.Ability(ability(kind, AbilityAction.Request))

    private fun stopMsg(kind: String) = SignalingMessage.Ability(ability(kind, AbilityAction.Stop))

    @Test
    fun `a request is sent and nothing opens before the grant`() {
        val c = client()
        assertEquals(AbilityClient.AskResult.SENT, c.ask("input"))
        assertEquals(listOf(request("input")), sent)
        assertTrue(opened.isEmpty())
        assertEquals(AbilityClient.State.ASKED, c.state("input"))
        c.onMessage(ability("input", AbilityAction.Grant))
        assertEquals(listOf("input"), opened.map { it.label })
        assertEquals(listOf("open input"), events)
        assertEquals(AbilityClient.State.OPEN, c.state("input"))
    }

    @Test
    fun `a grant that was never asked for opens nothing`() {
        val c = client()
        c.onMessage(ability("camera", AbilityAction.Grant))
        assertTrue(opened.isEmpty())
        assertEquals(AbilityClient.State.IDLE, c.state("camera"))
        // Nor a second grant after the first.
        c.ask("camera")
        c.onMessage(ability("camera", AbilityAction.Grant))
        c.onMessage(ability("camera", AbilityAction.Grant))
        assertEquals(1, opened.size)
    }

    @Test
    fun `a deny ends the ask and opens nothing`() {
        val c = client()
        c.ask("notices")
        c.onMessage(ability("notices", AbilityAction.Deny(AbilityDenyReason.DENIED)))
        assertTrue(opened.isEmpty())
        assertEquals(listOf("denied notices denied"), events)
        assertEquals(AbilityClient.State.IDLE, c.state("notices"))
        // A grant after the deny is not a yes.
        c.onMessage(ability("notices", AbilityAction.Grant))
        assertTrue(opened.isEmpty())
    }

    @Test
    fun `the computer's stop tells the driver first and then closes the channel`() {
        val c = client()
        c.ask("input")
        c.onMessage(ability("input", AbilityAction.Grant))
        c.onMessage(ability("input", AbilityAction.Stop))
        assertEquals(listOf("open input", "ended input computer=true channelOpen=true"), events)
        assertTrue(opened.single().closed)
        // The phone does not answer the computer's stop with one of its own.
        assertEquals(listOf(request("input")), sent)
        assertEquals(AbilityClient.State.IDLE, c.state("input"))
    }

    @Test
    fun `a deny after the grant (a revoke) closes the channel`() {
        val c = client()
        c.ask("camera")
        c.onMessage(ability("camera", AbilityAction.Grant))
        c.onMessage(ability("camera", AbilityAction.Deny(AbilityDenyReason.OTHER)))
        assertTrue(opened.single().closed)
        assertEquals(AbilityClient.State.IDLE, c.state("camera"))
    }

    @Test
    fun `the phone's stop sends stop and closes the channel, and may ask again`() {
        val c = client()
        c.ask("input")
        c.onMessage(ability("input", AbilityAction.Grant))
        c.stop("input")
        assertEquals(listOf(request("input"), stopMsg("input")), sent)
        assertTrue(opened.single().closed)
        assertEquals(AbilityClient.AskResult.SENT, c.ask("input"))
    }

    @Test
    fun `stopping while still asked withdraws the request`() {
        val c = client()
        c.ask("camera")
        c.stop("camera")
        assertEquals(listOf(request("camera"), stopMsg("camera")), sent)
        // The late grant opens nothing.
        c.onMessage(ability("camera", AbilityAction.Grant))
        assertTrue(opened.isEmpty())
    }

    @Test
    fun `a channel that closes under us tells the computer stop`() {
        val c = client()
        c.ask("notices")
        c.onMessage(ability("notices", AbilityAction.Grant))
        val ch = opened.single()
        c.channelClosed("notices", Channel("notices")) // not ours: ignored
        assertEquals(AbilityClient.State.OPEN, c.state("notices"))
        c.channelClosed("notices", ch)
        assertEquals(stopMsg("notices"), sent.last())
        assertEquals(AbilityClient.State.IDLE, c.state("notices"))
    }

    @Test
    fun `a channel that cannot open gives the grant back`() {
        val c = client()
        openFails = true
        c.ask("input")
        c.onMessage(ability("input", AbilityAction.Grant))
        assertEquals(stopMsg("input"), sent.last())
        assertEquals(AbilityClient.State.IDLE, c.state("input"))
    }

    @Test
    fun `the end of the share closes every channel and sends nothing`() {
        val c = client()
        c.ask("input")
        c.onMessage(ability("input", AbilityAction.Grant))
        c.ask("camera")
        c.onMessage(ability("camera", AbilityAction.Grant))
        c.ask("notices")
        val before = sent.size
        c.end()
        assertTrue(opened.all { it.closed })
        assertEquals(before, sent.size)
        assertEquals(AbilityClient.AskResult.ENDED, c.ask("input"))
        c.onMessage(ability("input", AbilityAction.Grant))
        assertEquals(2, opened.size)
    }

    @Test
    fun `one ask at a time per kind, only known kinds, only with data channels`() {
        val c = client()
        c.ask("input")
        assertEquals(AbilityClient.AskResult.ALREADY, c.ask("input"))
        assertEquals(AbilityClient.AskResult.UNKNOWN_KIND, c.ask("clipboard"))
        assertEquals(1, sent.size)
        assertEquals(AbilityClient.AskResult.NO_DATA_CHANNELS, client(dataChannels = false).ask("input"))
        assertEquals(1, sent.size)
    }

    @Test
    fun `a request from the computer is answered unsupported`() {
        val c = client()
        c.onMessage(ability("input", AbilityAction.Request))
        c.onMessage(ability("clipboard", AbilityAction.Request))
        assertEquals(
            listOf("input", "clipboard").map {
                SignalingMessage.Ability(ability(it, AbilityAction.Deny(AbilityDenyReason.UNSUPPORTED)))
            },
            sent,
        )
        assertFalse(events.isNotEmpty())
    }
}
