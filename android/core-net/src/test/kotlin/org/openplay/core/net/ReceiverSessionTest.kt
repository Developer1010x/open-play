package org.openplay.core.net

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PairingEngine
import org.openplay.core.protocol.RememberedSenders
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.SignalingMessage
import java.net.InetAddress
import java.util.Collections
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * [ReceiverSession] over the real server and a hand-written TLS client. The
 * engine is a stand-in (proof "right" passes, once); the real SPAKE2 through
 * the JNI library is RustSenderInteropTest in core-crypto.
 */
class ReceiverSessionTest {
    private val identity = SignalingServerTest.identity
    private val events = LinkedBlockingQueue<ServerEvent>(64)
    private lateinit var server: SignalingServer
    private lateinit var session: ReceiverSession
    private val clients = mutableListOf<TestClient>()
    private val logs = Collections.synchronizedList(mutableListOf<String>())
    private val media = LinkedBlockingQueue<Pair<Long, SignalingMessage>>()
    private val changes = LinkedBlockingQueue<Pair<GateStatus, List<Admitted>>>()
    private val ended = LinkedBlockingQueue<Long>()

    /** One code, "123456"; a proof of "right" passes, once per handle. */
    private class StandInEngine : PairingEngine {
        private val spent = HashSet<Long>()
        private var next = 1L
        val live = Collections.synchronizedSet(HashSet<Long>())

        override fun startReceiver(ownFingerprint: ByteArray) = next++.also { live += it }
        override fun code(handle: Long) = "123456".toByteArray()
        override fun message(handle: Long) = "aa".toByteArray()
        override fun finish(handle: Long, peerMessage: ByteArray) = Unit
        override fun checkProof(handle: Long, proof: ByteArray): Boolean {
            if (!spent.add(handle)) throw RuntimeException("Rust error: openplay pairing error 3 SPENT")
            return String(proof) == "right"
        }
        override fun makeProof(handle: Long) = "bb".toByteArray()
        override fun rememberedSecret(handle: Long) = "cc".toByteArray()
        override fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray) = throw UnsupportedOperationException()
        override fun authNonce(handle: Long) = throw UnsupportedOperationException()
        override fun authSetPeerNonce(handle: Long, peerNonce: ByteArray) = throw UnsupportedOperationException()
        override fun authProof(handle: Long) = throw UnsupportedOperationException()
        override fun authCheck(handle: Long, proof: ByteArray) = throw UnsupportedOperationException()
        override fun free(handle: Long) {
            live -= handle
        }
    }

    private val engine = StandInEngine()

    private fun start() {
        server = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start()
        val noneRemembered = object : RememberedSenders {
            override fun secret(senderId: String): ByteArray? = null
            override fun remember(senderId: String, secret: ByteArray) = Unit
        }
        val gate = Gate(
            GateConfig("Phone"), engine, noneRemembered, identity.fingerprint, server.transport,
            onFailure = ReceiverSession.failureLog { logs += it },
        )
        session = ReceiverSession(
            server, events, gate,
            onChange = { s, a -> changes += s to a },
            onSessionMessage = { c, m -> media += c to m },
            onSessionEnded = { ended += it },
            clock = { RECEIVER_CLOCK },
            log = { logs += it },
        ).start()
    }

    @AfterEach
    fun stop() {
        clients.forEach { it.close() }
        if (::session.isInitialized) session.close()
        if (::server.isInitialized) server.close()
    }

    private fun client() = TestClient(server.port, identity.fingerprint).also { clients += it }

    private fun TestClient.send(m: SignalingMessage) = sendText(SignalingCodec.encode(m))

    private fun TestClient.receive(): SignalingMessage {
        val m = nextNotPing() ?: error("closed")
        assertEquals(WebSocket.OP_TEXT, m.opcode)
        return SignalingCodec.read(String(m.payload))
    }

    private fun request(id: String) = SignalingCodec.read(
        SignalingServerTest.REQUEST.replace("pinned-probe", id),
    )

    private inline fun <reified T : GateStatus> awaitStatus(): T {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (System.nanoTime() < deadline) {
            (session.status as? T)?.let { return it }
            Thread.sleep(10)
        }
        error("status is ${session.status}, not ${T::class.simpleName}")
    }

    @Test
    fun `Allow then the right proof lets the sender in, and only then does media get its messages`() {
        start()
        val c = client()
        c.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        assertEquals("Pinned probe", prompt.senderName)
        // An offer before Allow is not the media layer's business.
        c.send(SignalingMessage.SdpOffer("v=0"))
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        assertEquals(SignalingMessage.PairingChallenge("aa"), c.receive())
        assertEquals("123456", awaitStatus<GateStatus.ShowingCode>().code)

        c.send(SignalingMessage.PairingResponse("dd", "right"))
        assertTrue(c.receive() is SignalingMessage.PairingConfirm)
        assertTrue(c.receive() is SignalingMessage.SessionAccept)
        awaitStatus<GateStatus.Waiting>()
        assertEquals(listOf(prompt.connection), session.admitted.map { it.connection })
        assertTrue(media.isEmpty(), "nothing reached media before the sender was let in")

        c.send(SignalingMessage.SdpOffer("v=0 after"))
        assertEquals(prompt.connection to SignalingMessage.SdpOffer("v=0 after"), media.poll(5, TimeUnit.SECONDS))
        assertTrue(changes.any { it.second.isNotEmpty() }, "the listener heard about the admitted sender")
        assertTrue(engine.live.isEmpty())
    }

    /** Allow and the right proof; returns the sender's connection id. */
    private fun admit(c: TestClient, id: String = "a"): Long {
        c.send(request(id))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        c.receive()
        awaitStatus<GateStatus.ShowingCode>()
        c.send(SignalingMessage.PairingResponse("dd", "right"))
        c.receive()
        assertTrue(c.receive() is SignalingMessage.SessionAccept)
        return prompt.connection
    }

    @Test
    fun `a ping from a sender let in gets a pong with this device's clock, and media never sees it`() {
        start()
        val c = client()
        // Before Allow a ping is nobody's business: the next thing the sender hears is the challenge.
        c.send(request("a"))
        c.send(SignalingMessage.Ping(7u))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        assertEquals(SignalingMessage.PairingChallenge("aa"), c.receive())
        c.send(SignalingMessage.PairingResponse("dd", "right"))
        c.receive()
        c.receive()
        c.send(SignalingMessage.Ping(1234u))
        assertEquals(SignalingMessage.Pong(1234u, RECEIVER_CLOCK.toULong()), c.receive())
        c.send(SignalingMessage.SdpOffer("v=0"))
        assertEquals(SignalingMessage.SdpOffer("v=0"), media.poll(5, TimeUnit.SECONDS)?.second)
        assertTrue(media.isEmpty(), "no ping reached media")
    }

    @Test
    fun `the media layer hears once when the sender ends its session`() {
        start()
        val c = client()
        val id = admit(c)
        c.send(SignalingMessage.SessionEnd(org.openplay.core.protocol.SessionEndReason.USER_STOPPED))
        assertEquals(id, ended.poll(5, TimeUnit.SECONDS))
        Thread.sleep(100)
        assertTrue(ended.isEmpty(), "told once")
    }

    @Test
    fun `the media layer hears when the sender's connection is lost`() {
        start()
        val c = client()
        val id = admit(c)
        c.close()
        assertEquals(id, ended.poll(5, TimeUnit.SECONDS))
    }

    @Test
    fun `the media layer hears when the person taps End, and when the session closes`() {
        start()
        val first = client()
        val id = admit(first)
        session.endSession(id)
        assertEquals(id, ended.poll(5, TimeUnit.SECONDS))
        awaitStatus<GateStatus.Waiting>()
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (session.admitted.isNotEmpty() && System.nanoTime() < deadline) Thread.sleep(10)

        val second = client()
        val id2 = admit(second, "b")
        session.close()
        assertEquals(id2, ended.poll(5, TimeUnit.SECONDS))
        assertTrue(ended.isEmpty(), "told once")
    }

    @Test
    fun `a wrong proof is refused, and a second guess on the same Allow gets nothing`() {
        start()
        val c = client()
        c.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        c.receive()
        c.send(SignalingMessage.PairingResponse("dd", "wrong"))
        c.send(SignalingMessage.PairingResponse("dd", "right"))
        assertEquals(SignalingMessage.SessionReject(org.openplay.core.protocol.RejectReason.WRONG_CODE), c.receive())
        assertTrue(c.closedByServer() != null, "the connection is closed after a wrong code")
        awaitStatus<GateStatus.Waiting>()
        assertTrue(session.admitted.isEmpty())
        assertTrue(engine.live.isEmpty())
    }

    @Test
    fun `a second sender gets busy while a prompt is up, and Deny refuses the first`() {
        start()
        val first = client()
        first.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        val second = client()
        second.send(request("b"))
        assertEquals(SignalingMessage.SessionReject(org.openplay.core.protocol.RejectReason.BUSY), second.receive())
        assertEquals(prompt, session.status, "the second sender did not touch the prompt on screen")

        session.decide(prompt.connection, prompt.prompt, accept = false, remember = false)
        assertEquals(SignalingMessage.SessionReject(org.openplay.core.protocol.RejectReason.DENIED), first.receive())
        awaitStatus<GateStatus.Waiting>()
    }

    @Test
    fun `a sender that goes away takes its code off the screen`() {
        start()
        val c = client()
        c.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        awaitStatus<GateStatus.ShowingCode>()
        c.close()
        awaitStatus<GateStatus.Waiting>()
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (engine.live.isNotEmpty() && System.nanoTime() < deadline) Thread.sleep(10)
        assertTrue(engine.live.isEmpty(), "the handle is freed")
    }

    @Test
    fun `closing the session takes the code off the screen and frees its handle`() {
        start()
        val c = client()
        c.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        awaitStatus<GateStatus.ShowingCode>()
        session.close()
        assertEquals(GateStatus.Waiting, session.status, "no code left on screen for a server that is gone")
        assertTrue(engine.live.isEmpty(), "the handle is freed")
        assertTrue(session.admitted.isEmpty())
    }

    private companion object {
        const val RECEIVER_CLOCK = 987_654_321L
    }

    @Test
    fun `nothing logged holds the code`() {
        start()
        val c = client()
        c.send(request("a"))
        val prompt = awaitStatus<GateStatus.PendingConsent>()
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        c.receive()
        c.send(SignalingMessage.PairingResponse("dd", "wrong"))
        c.receive()
        awaitStatus<GateStatus.Waiting>()
        // A late tap on the old prompt is ignored, and logs nothing either.
        session.decide(prompt.connection, prompt.prompt, accept = true, remember = false)
        Thread.sleep(100)
        assertFalse(logs.any { "123456" in it }, logs.toString())
        assertFalse(changes.any { "123456" in it.first.toString() }, "a status printed for a log holds the code")
    }
}
