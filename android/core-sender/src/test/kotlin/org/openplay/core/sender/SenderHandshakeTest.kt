package org.openplay.core.sender

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertInstanceOf
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage

/** The states of handshake.rs, ported: the same cases as its Rust tests, and more. */
class SenderHandshakeTest {
    private val fp = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99"
    private val pairing = FakePairing()
    private val link = FakeLink()

    private fun handshake(control: ShareControl = FakeControl(), secret: ByteArray? = null, store: RememberedReceivers? = null) =
        SenderHandshake(pairing, fp, secret, store, control)

    /** A reconnect must not become a way to keep troubling someone who said no. */
    @Test
    fun `a denied sender is not allowed to retry`() {
        for (reason in listOf(RejectReason.DENIED, RejectReason.VERSION_MISMATCH, RejectReason.WRONG_CODE, RejectReason.NO_COMPATIBLE_CODECS)) {
            val l = FakeLink().apply { reply(SignalingMessage.SessionReject(reason)) }
            val e = assertThrows(ShareRefused::class.java) { handshake().waitForAccept(l) }
            assertEquals(SenderHandshake.describe(reason), e.message)
        }
    }

    @Test
    fun `a busy receiver or a dropped link may be retried`() {
        link.reply(SignalingMessage.SessionReject(RejectReason.BUSY))
        assertInstanceOf(Admission.NotNow::class.java, handshake().waitForAccept(link))
        val dropped = FakeLink().apply { close() }
        assertInstanceOf(Admission.NotNow::class.java, handshake().waitForAccept(dropped))
    }

    /** `busy` is also the answer while a refused sender has to wait, so the text must be true then too. */
    @Test
    fun `the busy text also covers the wait after a refusal`() {
        val text = SenderHandshake.describe(RejectReason.BUSY)
        assertTrue(!text.contains("already showing"), text)
        assertTrue(text.contains("another device"), text)
        assertTrue(text.contains("wait after a refused try"), text)
    }

    /** A receiver that says how long the wait is has its number shown, in place of the guess. */
    @Test
    fun `a told wait is shown in seconds, and a refusal with it may be retried`() {
        link.reply(SignalingMessage.SessionReject(RejectReason.BUSY, 40u))
        val admission = assertInstanceOf(Admission.NotNow::class.java, handshake().waitForAccept(link))
        assertEquals("The receiver asks you to wait 40 seconds after a refused try. Then share again", admission.reason)
        assertEquals(
            "The receiver asks you to wait 1 second after a refused try. Then share again",
            SenderHandshake.describeWait(1u),
        )
    }

    /** The number is the receiver's own: one that no receiver gives is cut to the longest real wait. */
    @Test
    fun `a told wait is cut to the longest real one`() {
        for (secs in listOf(120u, 121u, 86_400u, UInt.MAX_VALUE)) {
            val text = SenderHandshake.describeWait(secs)
            assertTrue(text.contains("wait 120 seconds"), text)
        }
    }

    /** A wait of 0 s, or none (an older receiver, or one busy with another device), keeps the old words. */
    @Test
    fun `no told wait keeps the words that name both causes`() {
        for (wait in listOf(null, 0u)) {
            val busy = FakeLink()
            busy.reply(SignalingMessage.SessionReject(RejectReason.BUSY, wait))
            val admission = assertInstanceOf(Admission.NotNow::class.java, handshake().waitForAccept(busy))
            assertEquals(SenderHandshake.describe(RejectReason.BUSY), admission.reason)
        }
    }

    /** A wait with another reason changes nothing: it is still a "no". */
    @Test
    fun `a wait does not turn a refusal into something to retry`() {
        link.reply(SignalingMessage.SessionReject(RejectReason.DENIED, 40u))
        assertThrows(ShareRefused::class.java) { handshake().waitForAccept(link) }
    }

    /** A fake receiver which skips the code must not get the screen. */
    @Test
    fun `an accept without proof is refused`() {
        link.reply(accept())
        val e = assertThrows(ShareRefused::class.java) { handshake().waitForAccept(link) }
        assertTrue(e.message!!.contains("without checking the code"))
    }

    @Test
    fun `an accept after the code is sent but before the receiver's proof is refused`() {
        val control = FakeControl("123456")
        link.reply(SignalingMessage.PairingChallenge("spake-receiver"))
        val result = runCatching {
            Thread { // the accept arrives once our answer is out
                link.sent.take()
                link.reply(accept())
            }.start()
            handshake(control).waitForAccept(link)
        }
        assertInstanceOf(ShareRefused::class.java, result.exceptionOrNull())
        assertEquals(0, pairing.open, "every handle is freed")
    }

    @Test
    fun `a typed code pairs, the receiver's proof is checked, and the receiver is remembered`() {
        val store = MemoryReceivers()
        val control = FakeControl("123456")
        link.reply(SignalingMessage.PairingChallenge("spake-receiver"))
        val receiver = Thread {
            val answer = link.sent.take() as SignalingMessage.PairingResponse
            assertEquals(FakePairing.proof("sender", "123456", fp), answer.pinProof)
            link.reply(SignalingMessage.PairingConfirm(FakePairing.proof("receiver", "123456", fp), fp), accept())
        }.apply { start() }
        val admission = handshake(control, store = store).waitForAccept(link)
        receiver.join()
        assertInstanceOf(Admission.Accepted::class.java, admission)
        assertTrue(control.wantsCode)
        assertTrue(SenderHandshake.STATUS_ENTER_CODE in control.statuses && SenderHandshake.STATUS_CHECKING_CODE in control.statuses)
        assertEquals("secret-123456", String(store.secret(fp)!!))
        assertEquals(0, pairing.open)
    }

    @Test
    fun `a receiver that cannot prove the code is refused, and its accept never counts`() {
        val store = MemoryReceivers()
        link.reply(SignalingMessage.PairingChallenge("spake-receiver"))
        Thread {
            link.sent.take()
            link.reply(SignalingMessage.PairingConfirm("receiver-proof:999999:x:spake-receiver", fp), accept())
        }.start()
        val e = assertThrows(ShareRefused::class.java) { handshake(FakeControl("123456"), store = store).waitForAccept(link) }
        assertTrue(e.message!!.contains("could not prove"))
        assertTrue(store.map.isEmpty(), "nothing is remembered from a failed proof")
        assertEquals(0, pairing.open)
    }

    @Test
    fun `a confirm for a code never sent is refused`() {
        link.reply(SignalingMessage.PairingConfirm("anything", fp), accept())
        assertThrows(ShareRefused::class.java) { handshake().waitForAccept(link) }
    }

    @Test
    fun `a second challenge on one Allow is refused`() {
        link.reply(SignalingMessage.PairingChallenge("spake-receiver"), SignalingMessage.PairingChallenge("spake-receiver-2"))
        assertThrows(ShareRefused::class.java) { handshake(FakeControl(null)).waitForAccept(link) }
    }

    @Test
    fun `a remembered receiver proves the secret, no code is asked, and Allow still came first`() {
        val control = FakeControl()
        val secret = "secret-123456".toByteArray()
        link.reply(SignalingMessage.AuthChallenge("theirs"))
        Thread {
            val answer = link.sent.take() as SignalingMessage.AuthResponse
            assertEquals("auth-sender:secret-123456:theirs:${answer.nonce}", answer.proof)
            link.reply(SignalingMessage.AuthConfirm("auth-receiver:secret-123456:theirs:${answer.nonce}"), accept())
        }.start()
        assertInstanceOf(Admission.Accepted::class.java, handshake(control, secret).waitForAccept(link))
        assertFalse(control.wantsCode)
        assertEquals(0, pairing.open)
    }

    @Test
    fun `a receiver that fails the remembered proof is refused`() {
        link.reply(SignalingMessage.AuthChallenge("theirs"))
        Thread {
            link.sent.take()
            link.reply(SignalingMessage.AuthConfirm("auth-receiver:wrong"), accept())
        }.start()
        val e = assertThrows(ShareRefused::class.java) { handshake(secret = "s".toByteArray()).waitForAccept(link) }
        assertEquals("This is not the receiver paired with earlier", e.message)
        assertEquals(0, pairing.open)
    }

    @Test
    fun `an auth challenge without a secret, or an auth confirm never offered, is refused`() {
        link.reply(SignalingMessage.AuthChallenge("theirs"))
        assertThrows(ShareRefused::class.java) { handshake().waitForAccept(link) }
        val l = FakeLink().apply { reply(SignalingMessage.AuthConfirm("x"), accept()) }
        assertThrows(ShareRefused::class.java) { handshake(secret = "s".toByteArray()).waitForAccept(l) }
    }

    @Test
    fun `not paired forgets the old secret and is not retried`() {
        val store = MemoryReceivers().apply { remember(fp, "old".toByteArray()) }
        link.reply(SignalingMessage.SessionReject(RejectReason.NOT_PAIRED))
        assertThrows(ShareRefused::class.java) { handshake(secret = "old".toByteArray(), store = store).waitForAccept(link) }
        assertNull(store.secret(fp))
    }

    @Test
    fun `Stop ends the wait for Allow, which has no timeout of its own`() {
        val control = FakeControl()
        Thread {
            Thread.sleep(700)
            control.stopped = true
        }.start()
        val started = System.nanoTime()
        assertThrows(ShareRefused::class.java) { handshake(control).waitForAccept(link) }
        assertTrue((System.nanoTime() - started) / 1_000_000 >= 600, "it waited for Stop, not a timer")
    }

    @Test
    fun `something that is not a code is refused without a handle left open`() {
        link.reply(SignalingMessage.PairingChallenge("spake-receiver"))
        assertThrows(ShareRefused::class.java) { handshake(FakeControl("12ab")).waitForAccept(link) }
        assertEquals(0, pairing.open)
    }
}
