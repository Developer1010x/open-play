package org.openplay.core.net

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage
import java.io.IOException
import java.net.InetAddress
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * The server against a hand-written TLS WebSocket client, one test per limit
 * of server.rs. Timers are shortened; SignalingLimitsTest checks the defaults.
 */
class SignalingServerTest {
    companion object {
        val identity: ReceiverIdentity by lazy { ReceiverIdentity.generate() }

        /** What the Rust `pinned_probe` example sends (RustClientInteropTest checks the two agree). */
        const val REQUEST =
            """{"type":"session_request","sender_id":"pinned-probe","display_name":"Pinned probe","protocol_version":3,""" +
                """"capabilities":{"video_codecs":["h264"],"audio_codecs":["opus"],"max_resolution":null,"max_framerate":60,"supports_cursor":true},"paired":false}"""
    }

    private val events = LinkedBlockingQueue<ServerEvent>(64)
    private var server: SignalingServer? = null
    private val clients = mutableListOf<TestClient>()

    private fun start(limits: SignalingLimits = SignalingLimits()): Int {
        val s = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress(), limits).start()
        server = s
        return s.port
    }

    private fun client(port: Int, upgrade: Boolean = true) = TestClient(port, identity.fingerprint, upgrade = upgrade).also { clients += it }

    private fun nextMessage(): ServerEvent.Message {
        while (true) {
            val e = events.poll(5, TimeUnit.SECONDS) ?: error("no event within 5 s")
            if (e is ServerEvent.Message) return e
        }
    }

    /** The connection still answers: a ping gets its pong. */
    private fun assertOpen(c: TestClient) {
        c.send(WebSocket.OP_PING, "still there".toByteArray())
        val m = c.nextNotPing()
        assertEquals(WebSocket.OP_PONG, m?.opcode)
        assertEquals("still there", String(m!!.payload))
    }

    @AfterEach
    fun stop() {
        clients.forEach { it.close() }
        server?.close()
    }

    @Test
    fun `a request goes to the gate's queue and a reply comes back`() {
        val c = client(start())
        c.sendText(REQUEST)
        val e = nextMessage()
        val request = e.message as SignalingMessage.SessionRequest
        assertEquals("Pinned probe", request.displayName)
        assertEquals(3u, request.protocolVersion)
        assertTrue(server!!.handle(e.connection)!!.isConnected)

        server!!.transport.send(e.connection, SignalingMessage.SessionReject(RejectReason.BUSY))
        val reply = c.nextNotPing()!!
        assertEquals(WebSocket.OP_TEXT, reply.opcode)
        assertEquals("""{"type":"session_reject","reason":"busy"}""", reply.text())
    }

    @Test
    fun `close sends what is queued, then a close frame, and the gate hears it closed`() {
        val c = client(start())
        c.sendText(REQUEST)
        val e = nextMessage()
        assertTrue(e.reply.send(SignalingMessage.SessionReject(RejectReason.DENIED)))
        e.reply.close()
        assertEquals("""{"type":"session_reject","reason":"denied"}""", c.nextNotPing()!!.text())
        assertEquals(1000, c.closedByServer())
        val closed = events.poll(5, TimeUnit.SECONDS)
        assertEquals(ServerEvent.Closed(e.connection), closed)
        assertTrue(!e.reply.isConnected && !e.reply.send(SignalingMessage.SessionReject(RejectReason.BUSY)))
    }

    @Test
    fun `a wrong certificate is refused by a pinned client`() {
        val port = start()
        val other = ReceiverIdentity.generate().fingerprint
        assertThrows(javax.net.ssl.SSLHandshakeException::class.java) { TestClient(port, other).close() }
    }

    @Test
    fun `text that does not parse or validate is dropped with no reply`() {
        val c = client(start())
        c.sendText("not json")
        c.sendText(REQUEST.replace("\"Pinned probe\"", "\"\"")) // display_name must not be empty
        c.sendText("""{"type":"no_such_type"}""")
        assertOpen(c)
        assertNull(events.poll(200, TimeUnit.MILLISECONDS))
    }

    @Test
    fun `the server pings, and answers a ping with a pong`() {
        val c = client(start(SignalingLimits(keepaliveIntervalMs = 150)))
        assertEquals(WebSocket.OP_PING, c.next()?.opcode)
        assertOpen(c)
    }

    @Test
    fun `a frame of 64 KiB is read and one byte more closes with 1009`() {
        val c = client(start())
        c.sendText(" ".repeat(64 * 1024)) // not JSON, so dropped, but within the limit
        assertOpen(c)
        // Only the header of a longer frame: it is refused before any payload is read.
        val n = 64 * 1024 + 1
        c.sendRaw(byteArrayOf(0x81.toByte(), (0x80 or 127).toByte(), 0, 0, 0, 0, 0, (n shr 16).toByte(), (n shr 8).toByte(), n.toByte(), 1, 2, 3, 4))
        assertEquals(1009, c.closedByServer())
    }

    @Test
    fun `a fragmented message over 64 KiB in all closes with 1009`() {
        val c = client(start())
        c.send(WebSocket.OP_TEXT, ByteArray(40_000) { ' '.code.toByte() }, fin = false)
        // Only the header of the last fragment: 40 000 + 30 000 is refused on it.
        c.sendRaw(byteArrayOf(0x80.toByte(), (0x80 or 126).toByte(), (30_000 shr 8).toByte(), 30_000.toByte(), 1, 2, 3, 4))
        assertEquals(1009, c.closedByServer())
    }

    @Test
    fun `a fragmented request is put back together`() {
        val c = client(start())
        val bytes = REQUEST.toByteArray()
        c.send(WebSocket.OP_TEXT, bytes.copyOfRange(0, 50), fin = false)
        c.send(WebSocket.OP_PING, ByteArray(0)) // a control frame between fragments is allowed
        c.send(WebSocket.OP_CONTINUATION, bytes.copyOfRange(50, bytes.size))
        assertTrue(nextMessage().message is SignalingMessage.SessionRequest)
    }

    @Test
    fun `an unmasked client frame or invalid UTF-8 is a protocol error`() {
        val port = start()
        val a = client(port)
        a.sendRaw(byteArrayOf(0x81.toByte(), 0x00))
        assertEquals(1002, a.closedByServer())
        val b = client(port)
        b.send(WebSocket.OP_TEXT, byteArrayOf(0xC3.toByte(), 0x28))
        assertEquals(1007, b.closedByServer())
    }

    @Test
    fun `more than 50 messages in a second closes the connection`() {
        val c = client(start())
        repeat(51) { c.send(WebSocket.OP_PING, ByteArray(0)) }
        assertNotNull(c.closedByServer())
    }

    @Test
    fun `50 messages in a second are fine`() {
        val c = client(start())
        repeat(49) { c.send(WebSocket.OP_PING, ByteArray(0)) }
        repeat(49) { assertEquals(WebSocket.OP_PONG, c.nextNotPing()?.opcode) }
        assertOpen(c) // the 50th
    }

    @Test
    fun `no session request before the hello deadline closes the connection`() {
        val c = client(start(SignalingLimits(helloDeadlineMs = 300)))
        c.sendText("""{"type":"ping","timestamp_ms":1}""") // valid, but not a request
        val started = System.nanoTime()
        assertNotNull(c.closedByServer())
        assertTrue(System.nanoTime() - started < 3_000_000_000L)
    }

    @Test
    fun `a session request in time keeps the connection past the hello deadline`() {
        val c = client(start(SignalingLimits(helloDeadlineMs = 300)))
        c.sendText(REQUEST)
        nextMessage()
        Thread.sleep(600)
        assertOpen(c)
    }

    @Test
    fun `a connection silent past the idle timeout is closed`() {
        val c = client(start(SignalingLimits(idleTimeoutMs = 300)))
        c.sendText(REQUEST)
        nextMessage()
        assertNotNull(c.closedByServer())
    }

    @Test
    fun `a peer that never starts TLS, or never upgrades, is dropped at the handshake timeout`() {
        val port = start(SignalingLimits(handshakeTimeoutMs = 300))
        // The server may say a TLS alert on its way out; the stream must end either way.
        rawSocket(port).use { assertTrue(droppedBeforeTimeout(it.getInputStream())) }
        val c = client(port, upgrade = false)
        assertTrue(droppedBeforeTimeout(c.socket.inputStream))
    }

    @Test
    fun `a request that is not a WebSocket upgrade gets 400`() {
        val c = client(start(), upgrade = false)
        c.sendRaw("GET / HTTP/1.1\r\nHost: x\r\n\r\n".toByteArray())
        val answer = c.socket.inputStream.readBytes().toString(Charsets.US_ASCII)
        assertTrue(answer.startsWith("HTTP/1.1 400 "), answer)
    }

    @Test
    fun `a fourth connection from one address is refused, and the slot comes back`() {
        val port = start()
        val held = (1..3).map { client(port) }
        assertThrows(IOException::class.java) { TestClient(port, identity.fingerprint).close() }
        held[0].close()
        assertTrue(eventually { runCatching { client(port) }.isSuccess })
    }

    @Test
    fun `connections over the total limit are refused`() {
        val port = start(SignalingLimits(maxConnections = 2, maxConnectionsPerIp = 5))
        client(port)
        client(port)
        assertThrows(IOException::class.java) { TestClient(port, identity.fingerprint).close() }
    }

    /** The server ended the stream (FIN or RST, a timed-out connection gets an RST) before the client's read timeout. */
    private fun droppedBeforeTimeout(input: java.io.InputStream): Boolean =
        try {
            while (input.read() >= 0) {}
            true
        } catch (_: java.net.SocketTimeoutException) {
            false
        } catch (_: IOException) {
            true
        }

    private fun eventually(check: () -> Boolean): Boolean {
        val until = System.nanoTime() + 3_000_000_000L
        while (System.nanoTime() < until) {
            if (check()) return true
            Thread.sleep(50)
        }
        return false
    }
}
