package org.openplay.core.net

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PairingEngine
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.RememberedSenders
import org.openplay.core.protocol.SignalingMessage
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * [SignalingServer.feed]: a connection the server did not accept itself (a
 * pipe through a Reach relay) gets the same TLS and limits, an address of its
 * own in 100::/64, and its events say `viaFeed`, which [ReceiverSession] hands
 * to the gate as `viaRelay`.
 *
 * The stream fed here is one end of a loopback socket pair, so that the
 * hand-written [TestClient] can sit on the other end; the server only ever sees
 * a [FedStream]. The real relay pipe is RustRelayInteropTest in core-reach.
 */
class SignalingServerFeedTest {
    private val identity = SignalingServerTest.identity
    private val events = LinkedBlockingQueue<ServerEvent>(64)
    private lateinit var server: SignalingServer
    private val clients = mutableListOf<TestClient>()
    private val listener = ServerSocket(0, 8, InetAddress.getLoopbackAddress())

    private fun start(limits: SignalingLimits = SignalingLimits()) {
        server = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress(), limits).start()
    }

    /** A stream whose other end is a client socket; [aborts] counts [FedStream.abort]. */
    private class Pair(val socket: Socket, val aborts: AtomicInteger = AtomicInteger()) : FedStream {
        override val inputStream: InputStream = socket.getInputStream()
        override val outputStream: OutputStream = socket.getOutputStream()

        override fun abort() {
            aborts.incrementAndGet()
            socket.close()
        }
    }

    /** Feeds one stream and connects a TLS WebSocket client through it. */
    private fun fedClient(): kotlin.Pair<TestClient, Pair> {
        var fed: Pair? = null
        val accepting = Thread {
            fed = Pair(listener.accept()).also { assertTrue(server.feed(it)) }
        }.apply { start() }
        val client = TestClient(listener.localPort, identity.fingerprint).also { clients += it }
        accepting.join(5_000)
        return client to fed!!
    }

    private fun nextMessage(): ServerEvent.Message {
        while (true) {
            val e = events.poll(5, TimeUnit.SECONDS) ?: error("no event within 5 s")
            if (e is ServerEvent.Message) return e
        }
    }

    @AfterEach
    fun stop() {
        clients.forEach { it.close() }
        if (::server.isInitialized) server.close()
        listener.close()
    }

    @Test
    fun `a fed stream gets TLS and signaling, marked as fed, with an address in 100 colon colon slash 64`() {
        start()
        val (client, _) = fedClient()
        client.sendText(SignalingServerTest.REQUEST)
        val e = nextMessage()
        assertTrue(e.viaFeed, "a fed connection must say so")
        assertTrue(inFedBlock(e.peer), "address ${e.peer}")
        assertEquals(fedAddress(e.connection), e.peer)

        server.transport.send(e.connection, SignalingMessage.SessionReject(RejectReason.BUSY))
        assertEquals("""{"type":"session_reject","reason":"busy"}""", client.nextNotPing()!!.text())
    }

    @Test
    fun `two fed senders never share an address, and a TCP sender is not marked as fed`() {
        start()
        val (first, _) = fedClient()
        val (second, _) = fedClient()
        val tcp = TestClient(server.port, identity.fingerprint).also { clients += it }
        first.sendText(SignalingServerTest.REQUEST)
        val a = nextMessage()
        second.sendText(SignalingServerTest.REQUEST)
        val b = nextMessage()
        tcp.sendText(SignalingServerTest.REQUEST)
        val c = nextMessage()
        assertNotEquals(a.peer, b.peer)
        assertTrue(a.viaFeed && b.viaFeed)
        assertFalse(c.viaFeed)
        assertFalse(inFedBlock(c.peer))
    }

    @Test
    fun `fed connections beyond the limit are closed, and the slot comes back`() {
        start(SignalingLimits(maxFedConnections = 1))
        val (first, _) = fedClient()
        first.sendText(SignalingServerTest.REQUEST)
        nextMessage()

        // The second is ended before TLS: the client sees the stream close.
        val accepted = LinkedBlockingQueue<Pair>()
        Thread { Pair(listener.accept()).also { accepted += it; assertTrue(server.feed(it)) } }.start()
        val refused = runCatching { TestClient(listener.localPort, identity.fingerprint).also { clients += it } }
        assertTrue(refused.isFailure, "the second fed connection was served")
        assertEquals(1, accepted.poll(5, TimeUnit.SECONDS)!!.aborts.get())

        first.close()
        val closed = generateSequence { events.poll(5, TimeUnit.SECONDS) }.first { it is ServerEvent.Closed }
        assertNotNull(closed)
        // The fed slot is free again (the release runs as the thread ends).
        Thread.sleep(200)
        val (third, _) = fedClient()
        third.sendText(SignalingServerTest.REQUEST)
        assertTrue(nextMessage().viaFeed)
    }

    @Test
    fun `a stopped server refuses a fed stream and aborts it`() {
        start()
        server.close()
        val local = Socket(InetAddress.getLoopbackAddress(), listener.localPort)
        val fed = Pair(listener.accept())
        assertFalse(server.feed(fed))
        assertEquals(1, fed.aborts.get())
        local.close()
    }

    @Test
    fun `closing the fed ones keeps those named and every TCP sender`() {
        start()
        val (kept, keptStream) = fedClient()
        val (dropped, droppedStream) = fedClient()
        val tcp = TestClient(server.port, identity.fingerprint).also { clients += it }
        kept.sendText(SignalingServerTest.REQUEST)
        val a = nextMessage()
        dropped.sendText(SignalingServerTest.REQUEST)
        val b = nextMessage()
        tcp.sendText(SignalingServerTest.REQUEST)
        val c = nextMessage()
        server.transport.send(b.connection, SignalingMessage.SessionReject(RejectReason.BUSY))

        server.closeFed { it == a.connection }
        // What was already queued, a refusal among it, still goes out first.
        assertEquals("""{"type":"session_reject","reason":"busy"}""", dropped.nextNotPing()!!.text())
        val closed = generateSequence { events.poll(5, TimeUnit.SECONDS) }.filterIsInstance<ServerEvent.Closed>().first()
        assertEquals(b.connection, closed.connection)
        awaitAbort(droppedStream)
        assertEquals(0, keptStream.aborts.get())
        assertTrue(server.handle(a.connection)!!.isConnected)
        assertTrue(server.handle(c.connection)!!.isConnected)
    }

    @Test
    fun `turning Reach off ends a relayed connection that never asked anything`() {
        start()
        val engine = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(PairingEngine::class.java)) { _, _, _ ->
            error("nothing is asked of the pairing library")
        } as PairingEngine
        val remembered = object : RememberedSenders {
            override fun secret(senderId: String): ByteArray? = null
            override fun remember(senderId: String, secret: ByteArray) = Unit
        }
        val gate = Gate(GateConfig("Phone"), engine, remembered, identity.fingerprint, server.transport)
        ReceiverSession(server, events, gate).start().use { session ->
            session.setReach(true)
            val (_, stream) = fedClient()
            assertEquals(0, stream.aborts.get())
            session.setReach(false)
            awaitAbort(stream)
        }
    }

    private fun awaitAbort(stream: Pair) {
        val by = System.nanoTime() + 8_000_000_000
        while (stream.aborts.get() == 0 && System.nanoTime() < by) Thread.sleep(20)
        assertTrue(stream.aborts.get() > 0, "the stream was not aborted")
    }

    @Test
    fun `the bridge gives up at its deadline and takes no other program's connection`() {
        val loopback = InetAddress.getLoopbackAddress()
        ServerSocket(0, 4, loopback).use { port ->
            val stranger = Socket(loopback, port.localPort)
            val near = Socket(loopback, port.localPort)
            val own = ownConnection(port, near, System.nanoTime() + 5_000_000_000)
            assertEquals(near.localPort, own.port)
            // Nothing of its own left to come: the deadline ends it, strangers or not.
            val second = Socket(loopback, port.localPort)
            val absent = Socket()
            assertThrows(SocketTimeoutException::class.java) { ownConnection(port, absent, System.nanoTime() + 200_000_000) }
            listOf(stranger, near, own, second, absent).forEach { it.close() }
        }
    }

    @Test
    fun `the relayed address block is 100 colon colon slash 64 and nothing else`() {
        assertEquals(InetAddress.getByName("100::7"), fedAddress(7))
        assertEquals(InetAddress.getByName("100::1:0:0:0"), fedAddress(1L shl 48))
        assertTrue(inFedBlock(InetAddress.getByName("100::5")))
        assertTrue(inFedBlock(InetAddress.getByName("100::ffff:ffff:ffff:ffff")))
        assertFalse(inFedBlock(InetAddress.getByName("100:0:0:1::5")))
        assertFalse(inFedBlock(InetAddress.getByName("101::5")))
        assertFalse(inFedBlock(InetAddress.getByName("1.0.0.0")))
        assertFalse(inFedBlock(InetAddress.getByName("::1")))
    }

    @Test
    fun `the session hands a fed request to the gate as relayed, which shows it as such and offers no remembering`() {
        start()
        val remembered = object : RememberedSenders {
            override fun secret(senderId: String): ByteArray = "saved".toByteArray()
            override fun remember(senderId: String, secret: ByteArray) = error("nothing is remembered over a relay")
        }
        val engine = object : PairingEngine {
            override fun startReceiver(ownFingerprint: ByteArray) = 1L
            override fun code(handle: Long) = "123456".toByteArray()
            override fun message(handle: Long) = "aa".toByteArray()
            override fun finish(handle: Long, peerMessage: ByteArray) = Unit
            override fun checkProof(handle: Long, proof: ByteArray) = false
            override fun makeProof(handle: Long) = throw UnsupportedOperationException()
            override fun rememberedSecret(handle: Long) = throw UnsupportedOperationException()
            override fun authStart(side: Int, secret: ByteArray, receiverFingerprint: ByteArray) =
                error("a relayed sender must never take the remembered path")
            override fun authNonce(handle: Long) = throw UnsupportedOperationException()
            override fun authSetPeerNonce(handle: Long, peerNonce: ByteArray) = throw UnsupportedOperationException()
            override fun authProof(handle: Long) = throw UnsupportedOperationException()
            override fun authCheck(handle: Long, proof: ByteArray) = throw UnsupportedOperationException()
            override fun free(handle: Long) = Unit
        }
        val gate = Gate(GateConfig("Phone"), engine, remembered, identity.fingerprint, server.transport)
        val changes = LinkedBlockingQueue<GateStatus>()
        ReceiverSession(server, events, gate, onChange = { s, _ -> changes += s }).start().use { session ->
            session.setReach(true)
            val (client, _) = fedClient()
            client.sendText(SignalingServerTest.REQUEST.replace("\"paired\":false", "\"paired\":true"))
            val prompt = generateSequence { changes.poll(5, TimeUnit.SECONDS) }.filterIsInstance<GateStatus.PendingConsent>().first()
            assertTrue(prompt.viaRelay, "the prompt must say the request came through a relay")
            session.decide(prompt.connection, prompt.prompt, accept = true, remember = true)
            val code = generateSequence { changes.poll(5, TimeUnit.SECONDS) }.filterIsInstance<GateStatus.ShowingCode>().first()
            assertTrue(code.viaRelay)
            assertEquals("""{"type":"pairing_challenge","receiver_pub_ecdh":"aa"}""", client.nextNotPing()!!.text())
        }
    }
}
