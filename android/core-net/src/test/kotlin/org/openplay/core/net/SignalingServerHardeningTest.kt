package org.openplay.core.net

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.SignalingMessage
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.BlockingQueue
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Regression tests for the security audit of core-net (H1, M1, M2, L1-L3).
 * Each one failed against the server before its fix.
 */
class SignalingServerHardeningTest {
    private val identity get() = SignalingServerTest.identity
    private val request get() = SignalingServerTest.REQUEST
    private var server: SignalingServer? = null
    private val closeables = mutableListOf<AutoCloseable>()

    private fun start(
        limits: SignalingLimits = SignalingLimits(),
        events: BlockingQueue<ServerEvent> = ArrayBlockingQueue(64),
        decode: (String) -> SignalingMessage = SignalingCodec::read,
        newThread: (String, Runnable) -> Thread = { name, r -> Thread(r, name) },
    ): SignalingServer =
        SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress(), limits, {}, decode, newThread)
            .start().also { server = it }

    private fun <T : AutoCloseable> keep(c: T) = c.also { closeables += it }

    @AfterEach
    fun stop() {
        closeables.forEach { c -> try { c.close() } catch (_: Exception) {} }
        // Not inline: before the H1 fix, close() could hang the whole test run.
        server?.let { s -> finishesWithin(3_000) { s.close() } }
    }

    /** Runs [action] on another thread; true if it finished within [ms]. */
    private fun finishesWithin(ms: Long, action: () -> Unit): Boolean {
        val t = Thread(action).apply { isDaemon = true; start() }
        t.join(ms)
        return !t.isAlive
    }

    private fun connectionThreads() = Thread.getAllStackTraces().keys.filter { it.isAlive && it.name.startsWith("openplay-signaling-") && it.name != "openplay-signaling-timers" && it.name != "openplay-signaling-accept" }

    // H1: a writer blocked on a peer that stopped reading held the TLS record lock,
    // so SSLSocket.close() on the single timer thread blocked it forever. No
    // handshake deadline fired after that, and server.close() hung.
    @Test
    fun `a peer that stops reading cannot stall the timers or close()`() {
        val events = ArrayBlockingQueue<ServerEvent>(64)
        val s = start(SignalingLimits(handshakeTimeoutMs = 500), events)
        val stuck = keep(TestClient(s.port, identity.fingerprint, receiveBuffer = 1024))
        stuck.sendText(request)
        val handle = (events.poll(5, TimeUnit.SECONDS) as ServerEvent.Message).reply
        // Replies the client never reads, until its buffers and ours are full.
        val big = SignalingMessage.SdpOffer("v=0\r\n" + "a=x\r\n".repeat(12_000))
        val until = System.nanoTime() + 3_000_000_000L
        while (System.nanoTime() < until) {
            if (!handle.send(big)) Thread.sleep(20)
        }
        Thread.sleep(1_500) // the write alarm (500 ms) has fired by now
        // A silent TCP peer must still be dropped at the handshake timeout.
        val silent = keep(Socket())
        silent.connect(InetSocketAddress(InetAddress.getLoopbackAddress(), s.port))
        silent.soTimeout = 4_000
        val dropped = try {
            while (silent.getInputStream().read() >= 0) {}
            true
        } catch (_: java.net.SocketTimeoutException) {
            false
        } catch (_: IOException) {
            true // reset: dropped
        }
        assertTrue(dropped, "a silent connection outlived the handshake timeout: the timer thread is stuck")
        assertTrue(finishesWithin(3_000) { s.close() }, "server.close() hung")
    }

    // M1: soTimeout applies to each socket read, and the JDK reads one TLS record
    // with many of them, so a peer trickling one record stretched the deadline.
    @Test
    fun `trickling one TLS record does not stretch the hello deadline`() {
        val s = start(SignalingLimits(helloDeadlineMs = 700))
        val relay = keep(TrickleRelay(s.port))
        val c = keep(TestClient(relay.port, identity.fingerprint, timeoutMs = 10_000))
        relay.trickle = true // from here on, one byte every 150 ms
        val started = System.nanoTime()
        c.sendText(request) // one record of ~250 bytes: ~40 s at that pace
        val closed = try {
            c.next()
            true
        } catch (_: java.net.SocketTimeoutException) {
            false
        } catch (_: IOException) {
            true
        }
        val tookMs = (System.nanoTime() - started) / 1_000_000
        assertTrue(closed && tookMs < 4_000, "closed=$closed after $tookMs ms; the hello deadline is 700 ms")
    }

    // M2: an unbounded queue gives no backpressure, contrary to the KDoc.
    @Test
    fun `an unbounded event queue is refused`() {
        assertThrows(IllegalArgumentException::class.java) {
            SignalingServer.bind(identity.sslContext(), 0, LinkedBlockingQueue(), InetAddress.getLoopbackAddress()).close()
        }
        // One already holding an event reports a little less than Int.MAX_VALUE free.
        val used = LinkedBlockingQueue<ServerEvent>()
        used.add(ServerEvent.Closed(1L))
        assertThrows(IllegalArgumentException::class.java) {
            SignalingServer.bind(identity.sslContext(), 0, used, InetAddress.getLoopbackAddress()).close()
        }
    }

    // M2: a reader blocked in events.put() with a stalled consumer outlived close().
    @Test
    fun `close() with a stalled consumer leaves no connection threads`() {
        val s = start(events = ArrayBlockingQueue(1))
        val c = keep(TestClient(s.port, identity.fingerprint))
        c.sendText(request) // fills the queue
        c.sendText(request) // blocks the reader in put()
        Thread.sleep(300)
        assertTrue(connectionThreads().isNotEmpty())
        s.close()
        val until = System.nanoTime() + 3_000_000_000L
        while (connectionThreads().isNotEmpty() && System.nanoTime() < until) Thread.sleep(50)
        assertEquals(emptyList<String>(), connectionThreads().map { it.name })
    }

    // L1: any exception from the decoder must drop the message, not the thread
    // (an uncaught exception ends an Android app). No real input is known to make
    // SignalingCodec.read throw anything but ParseException, so a decoder that
    // does is put in.
    @Test
    fun `a decoder that throws drops the message, not the connection`() {
        val uncaught = AtomicInteger()
        val s = start(
            decode = { text -> if ("boom" in text) throw IllegalStateException("boom") else SignalingCodec.read(text) },
            newThread = { name, r -> Thread(r, name).apply { setUncaughtExceptionHandler { _, _ -> uncaught.incrementAndGet() } } },
        )
        val c = keep(TestClient(s.port, identity.fingerprint))
        c.sendText("boom")
        c.send(WebSocket.OP_PING, "alive".toByteArray())
        assertEquals("alive", c.nextNotPing()?.payload?.let(::String))
        assertEquals(0, uncaught.get())
    }

    // L2: a thread that could not start killed the accept loop and leaked slots.
    @Test
    fun `a connection thread that fails to start does not stop the server`() {
        val failures = AtomicInteger(1)
        val s = start(
            limits = SignalingLimits(maxConnections = 1),
            newThread = { name, r ->
                if (!name.endsWith("-write") && failures.getAndDecrement() > 0) throw OutOfMemoryError("unable to create native thread")
                Thread(r, name)
            },
        )
        assertThrows(IOException::class.java) { TestClient(s.port, identity.fingerprint).close() }
        val c = keep(TestClient(s.port, identity.fingerprint)) // the one slot came back, and accept goes on
        c.send(WebSocket.OP_PING, "x".toByteArray())
        assertEquals(WebSocket.OP_PONG, c.nextNotPing()?.opcode)
    }

    // L3: CBC suites are not offered, as in rustls.
    @Test
    fun `a CBC cipher suite is refused`() {
        val s = start()
        assertThrows(javax.net.ssl.SSLHandshakeException::class.java) {
            TestClient(s.port, identity.fingerprint, cipherSuites = arrayOf("TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256")).close()
        }
        // The rustls TLS 1.2 suite still works.
        keep(TestClient(s.port, identity.fingerprint, cipherSuites = arrayOf("TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256")))
    }
}

/** A TCP relay that, once [trickle] is set, forwards client bytes one at a time, 150 ms apart. */
class TrickleRelay(target: Int) : AutoCloseable {
    private val listener = ServerSocket(0, 1, InetAddress.getLoopbackAddress())
    val port: Int = listener.localPort

    @Volatile
    var trickle = false
    private val sockets = mutableListOf<Socket>()

    init {
        Thread {
            val client = try {
                listener.accept()
            } catch (_: IOException) {
                return@Thread
            }
            val server = Socket(InetAddress.getLoopbackAddress(), target)
            synchronized(sockets) {
                sockets += client
                sockets += server
            }
            pump(server, client, slow = false)
            pump(client, server, slow = true)
        }.apply { isDaemon = true; start() }
    }

    private fun pump(from: Socket, to: Socket, slow: Boolean) {
        Thread {
            val buf = ByteArray(4096)
            try {
                while (true) {
                    val n = from.getInputStream().read(buf)
                    if (n < 0) break
                    if (slow && trickle) {
                        for (i in 0 until n) {
                            to.getOutputStream().write(buf[i].toInt())
                            to.getOutputStream().flush()
                            Thread.sleep(150)
                        }
                    } else {
                        to.getOutputStream().write(buf, 0, n)
                        to.getOutputStream().flush()
                    }
                }
            } catch (_: Exception) {
            } finally {
                quietly(from)
                quietly(to)
            }
        }.apply { isDaemon = true; start() }
    }

    override fun close() {
        quietly(listener)
        synchronized(sockets) { sockets.forEach(::quietly) }
    }
}

private fun quietly(c: AutoCloseable) {
    try {
        c.close()
    } catch (_: Exception) {
    }
}
