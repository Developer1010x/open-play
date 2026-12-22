package org.openplay.core.reach

import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import org.openplay.core.crypto.JniPairingEngine
import org.openplay.core.crypto.Pairing
import org.openplay.core.net.Fingerprint
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ReceiverSession
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateConfig
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.RememberedSenders
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.SignalingMessage
import java.io.BufferedReader
import java.io.File
import java.io.InputStream
import java.io.InputStreamReader
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.cert.X509Certificate
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager
import kotlin.concurrent.thread

/**
 * The Kotlin client against the real Rust relay (`tools/openplay-relay`) and the
 * real Rust Reach client (`crates/net/openplay-reach/examples/reach_probe.rs`),
 * on 127.0.0.1:
 *
 * - a Kotlin receiver holds a place ([ReachPlace]); the Rust sender uses the ID,
 *   runs unpinned TLS and the signaling client through the pipe, which the place
 *   feeds to the real `core-net` SignalingServer (`feed`, no bridge), and its
 *   `SessionRequest` meets the real [Gate] with the real pairing library: the
 *   prompt says "relay", Allow with Remember ticked gives a code (and nothing is
 *   remembered), Deny refuses, each sender gets an address of its own, and
 *   after each refusal the next ID comes later;
 * - a Rust receiver parks (the real `SignalingServer`, fed the pipe); a Kotlin
 *   sender uses the ID, runs unpinned TLS and WebSocket through the pipe, and its
 *   `SessionRequest` reaches the Rust server, which answers.
 *
 * Skipped unless `-Popenplay.rustRelay`, `-Popenplay.rustReachProbe` and
 * `-Popenplay.jniLib` name the built binaries; `scripts/android-reach-interop`
 * builds all three and runs this class.
 *
 * No byte bridge: the receiver's server is fed the pipe itself, and the Kotlin
 * sender runs TLS straight over its pipe ([PipeSocket]).
 */
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class RustRelayInteropTest {
    private val relayBinary = System.getProperty("openplay.rustRelay").orEmpty()
    private val probe = System.getProperty("openplay.rustReachProbe").orEmpty()
    private val jniLib = System.getProperty("openplay.jniLib").orEmpty()
    private lateinit var relayProcess: Process
    private lateinit var relayUrl: String
    private val relayLog = StringBuffer()

    @BeforeAll
    fun startRelay() {
        assumeTrue(
            relayBinary.isNotEmpty() && probe.isNotEmpty() && jniLib.isNotEmpty(),
            "set -Popenplay.rustRelay, -Popenplay.rustReachProbe and -Popenplay.jniLib",
        )
        Pairing.load(File(jniLib).absoluteFile)
        val port = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { it.localPort }
        relayUrl = "ws://127.0.0.1:$port"
        relayProcess = ProcessBuilder(File(relayBinary).absolutePath, "--listen", "127.0.0.1:$port", "--refusal-delay-ms", "50")
            .redirectErrorStream(true)
            .start()
        thread(isDaemon = true) { relayProcess.inputStream.bufferedReader().forEachLine { relayLog.append(it).append('\n') } }
        val deadline = System.nanoTime() + 20_000_000_000
        while (true) {
            try {
                Socket("127.0.0.1", port).close()
                break
            } catch (e: java.io.IOException) {
                check(relayProcess.isAlive) { "the relay exited: $relayLog" }
                check(System.nanoTime() < deadline) { "the relay did not listen: $relayLog" }
                Thread.sleep(50)
            }
        }
        println("relay ${File(relayBinary).name} on $relayUrl")
    }

    @AfterAll
    fun stopRelay() {
        if (::relayProcess.isInitialized) {
            relayProcess.destroy()
            relayProcess.waitFor(5, TimeUnit.SECONDS)
            // The relay must never log an ID; the tests below used several.
            println("relay log:\n$relayLog")
        }
    }

    private fun client() = ReachClient(RelayAddress.parse(relayUrl))

    /** Starts the probe; its stdout lines arrive in the returned queue, then "EXIT <code>". */
    private fun runProbe(vararg args: String): LinkedBlockingQueue<String> {
        val process = ProcessBuilder(listOf(File(probe).absolutePath) + args).redirectErrorStream(true).start()
        val lines = LinkedBlockingQueue<String>()
        thread(isDaemon = true) {
            BufferedReader(InputStreamReader(process.inputStream)).forEachLine { lines += it }
            lines += "EXIT ${if (process.waitFor(30, TimeUnit.SECONDS)) process.exitValue() else -1}"
        }
        return lines
    }

    private fun LinkedBlockingQueue<String>.until(prefix: String, seen: MutableList<String>): String {
        while (true) {
            val line = poll(30, TimeUnit.SECONDS) ?: error("no '$prefix' from the probe; saw $seen")
            seen += line
            println("  reach_probe: ${if (line.startsWith("ID ")) "ID <hidden>" else line}")
            if (line.startsWith(prefix)) return line.removePrefix(prefix)
            if (line.startsWith("EXIT ")) error("the probe ended before '$prefix': $seen")
        }
    }

    @Test
    fun `a Kotlin receiver holds a place, and each Rust sender meets the real gate through the fed pipe`() {
        val identity = ReceiverIdentity.generate()
        val fromServer = LinkedBlockingQueue<ServerEvent>(64)
        val toGate = LinkedBlockingQueue<ServerEvent>(64)
        val requests = LinkedBlockingQueue<ServerEvent.Message>()
        val remembered = AtomicInteger()
        val store = object : RememberedSenders {
            override fun secret(senderId: String): ByteArray? = null
            override fun remember(senderId: String, secret: ByteArray) {
                remembered.incrementAndGet()
            }
        }
        SignalingServer.bind(identity.sslContext(), 0, fromServer, InetAddress.getLoopbackAddress()).start().use { server ->
            // Notes what the server says about each request on its way to the gate.
            thread(isDaemon = true, name = "tap") {
                try {
                    while (true) {
                        val e = fromServer.take()
                        if (e is ServerEvent.Message && e.message is SignalingMessage.SessionRequest) requests += e
                        toGate.put(e)
                    }
                } catch (_: InterruptedException) {
                }
            }
            val gate = Gate(GateConfig("Kotlin board"), JniPairingEngine(), store, identity.fingerprint, server.transport)
            val screen = LinkedBlockingQueue<GateStatus>()
            ReceiverSession(server, toGate, gate, onChange = { s, _ -> screen += s }).start().use { session ->
                session.setReach(true)
                val views = LinkedBlockingQueue<kotlin.Pair<Long, ReachView>>()
                val timing = ReachTiming(afterCastMs = 50, firstMs = 300, maxMs = 2_000, settleMs = 20_000, pollMs = 20)
                val place = ReachPlace(
                    client(),
                    server::feed,
                    { session.admitted.filter { it.viaRelay }.map { it.connection }.toSet() },
                    { false },
                    { views += System.nanoTime() / 1_000_000 to it },
                    timing,
                ).start()
                place.use {
                    fun nextId(): ReachId = generateSequence { views.poll(20, TimeUnit.SECONDS) ?: error("no ID") }
                        .map { it.second }.filterIsInstance<ReachView.Ready>().first().id
                    fun nextPause(): Long = generateSequence { views.poll(20, TimeUnit.SECONDS) ?: error("no pause") }
                        .first { it.second is ReachView.Pause }.let { (at, view) -> (view as ReachView.Pause).untilMs - at }
                    fun prompt(): GateStatus.PendingConsent = generateSequence { screen.poll(20, TimeUnit.SECONDS) ?: error("no prompt") }
                        .filterIsInstance<GateStatus.PendingConsent>().first()

                    // 1. Allow, with Remember ticked: a code, marked as relayed, and nothing remembered.
                    val first = nextId()
                    val lines = runProbe("sender", relayUrl, first.toText())
                    val seen = mutableListOf<String>()
                    lines.until("CONNECTED", seen)
                    // Unpinned, the Rust sender saw the Kotlin receiver's own certificate through the relay.
                    assertEquals(identity.fingerprint, lines.until("FINGERPRINT ", seen))
                    lines.until("SENT ", seen)
                    val ask = prompt()
                    assertTrue(ask.viaRelay, "the prompt must say the request came through a relay")
                    assertEquals("Reach probe", ask.senderName)
                    session.decide(ask.connection, ask.prompt, accept = true, remember = true)
                    val code = generateSequence { screen.poll(20, TimeUnit.SECONDS) ?: error("no code") }
                        .filterIsInstance<GateStatus.ShowingCode>().first()
                    assertTrue(code.viaRelay)
                    assertTrue(lines.until("RECEIVED ", seen).startsWith("""{"type":"pairing_challenge","receiver_pub_ecdh":"""))
                    assertEquals("0", lines.until("EXIT ", seen))
                    // The probe leaves without typing the code: not let in.
                    val firstPause = nextPause()

                    // 2. A new ID; Deny.
                    val second = nextId()
                    assertNotEquals(first.toText(), second.toText())
                    val lines2 = runProbe("sender", relayUrl, second.toText())
                    val seen2 = mutableListOf<String>()
                    lines2.until("SENT ", seen2)
                    val ask2 = prompt()
                    assertTrue(ask2.viaRelay)
                    session.decide(ask2.connection, ask2.prompt, accept = false, remember = false)
                    assertEquals("""{"type":"session_reject","reason":"denied"}""", lines2.until("RECEIVED ", seen2))
                    assertEquals("0", lines2.until("EXIT ", seen2))
                    val secondPause = nextPause()

                    // 3. Right after the Deny, the next sender still gets a prompt: relayed refusals
                    // start no cool-down, and its address is its own. The wait did the job instead.
                    val lines3 = runProbe("sender", relayUrl, nextId().toText())
                    val seen3 = mutableListOf<String>()
                    lines3.until("SENT ", seen3)
                    val ask3 = prompt()
                    assertTrue(ask3.viaRelay)
                    session.decide(ask3.connection, ask3.prompt, accept = false, remember = false)
                    assertEquals("""{"type":"session_reject","reason":"denied"}""", lines3.until("RECEIVED ", seen3))
                    assertEquals("0", lines3.until("EXIT ", seen3))

                    val peers = generateSequence { requests.poll(1, TimeUnit.SECONDS) }.take(3).toList()
                    assertEquals(3, peers.size)
                    assertTrue(peers.all { it.viaFeed }, "every relayed request is marked as fed")
                    assertEquals(3, peers.map { it.peer }.toSet().size, "two relayed senders shared an address: ${peers.map { it.peer }}")
                    assertEquals(0, remembered.get(), "a relayed sender was remembered")
                    // Each refusal makes the wait for the next ID longer (300 ms, then 600 ms).
                    assertTrue(firstPause <= timing.firstMs && secondPause > timing.firstMs, "pauses $firstPause, $secondPause")
                    println("  three relayed senders, addresses ${peers.map { it.peer.hostAddress }}, pauses $firstPause ms then $secondPause ms")
                }
            }
        }
    }

    @Test
    fun `a Rust receiver parks, and the Kotlin sender's request reaches its server`() {
        val lines = runProbe("receiver", relayUrl)
        val seen = mutableListOf<String>()
        val fingerprint = lines.until("FINGERPRINT ", seen)
        val target = ReachTarget.typed(relayUrl, lines.until("ID ", seen))

        val pipe = target.connect(client())
        val seenFingerprint = arrayOfNulls<String>(1)
        val inner = tlsOverPipe(pipe, seenFingerprint)
        val ws = ClientWebSocket.open(inner, inner.inputStream, inner.outputStream, "openplay.invalid", "/", 64 * 1024)
        // Unpinned: the certificate seen through the relay is the Rust receiver's own.
        assertEquals(fingerprint, seenFingerprint[0])

        val request = SignalingMessage.SessionRequest(
            senderId = "kotlin-reach",
            displayName = "Kotlin over Reach",
            protocolVersion = 3u,
            capabilities = Capabilities(listOf("h264"), emptyList(), null, 30u, true),
            paired = false,
        )
        ws.sendText(SignalingCodec.encode(request))
        lines.until("CONNECTED", seen)
        assertEquals(SignalingCodec.encode(request), lines.until("RECEIVED ", seen))
        assertEquals("true", lines.until("VIA_FEED ", seen))

        val reply = generateSequence { ws.next() }.first { it.opcode == ClientWebSocket.OP_TEXT }
        assertEquals(SignalingMessage.SessionReject(RejectReason.BUSY), SignalingCodec.read(reply.text()))
        assertEquals("0", lines.until("EXIT ", seen))
        ws.abort()

        // The typed ID works once, here and at the relay.
        val used = kotlin.runCatching { target.connect(client()) }.exceptionOrNull() as ReachException
        assertEquals(ReachError.USED, used.error)
    }

    @Test
    fun `an ID is used up by its first sender, and a wrong one is refused alike`() {
        val parked = client().park()
        val text = parked.id.toText()
        val receiver = thread(isDaemon = true) { parked.paired().use { it.inputStream.read() } }
        client().connect(ReachId.of(text)).use { pipe ->
            val second = kotlin.runCatching { ReachTarget.typed(relayUrl, text).connect(client()) }.exceptionOrNull() as ReachException
            assertEquals(ReachError.UNKNOWN_ID, second.error)
            pipe.outputStream.write(1)
        }
        receiver.join(5_000)
        val unknown = kotlin.runCatching { client().connect(ReachId.random()) }.exceptionOrNull() as ReachException
        assertEquals(ReachError.UNKNOWN_ID, unknown.error)
        assertFalse(relayLog.contains(text), "the relay logged an ID")
    }

    @Test
    fun `with Kotlin on both ends, bytes cross the Rust relay unchanged, both ways`() {
        val parked = client().park()
        val payload = ByteArray(100_000) { (it * 31).toByte() }
        val echoed = thread(isDaemon = true) {
            parked.paired().use { pipe ->
                val got = pipe.inputStream.readNBytes(payload.size)
                pipe.outputStream.write(got)
            }
        }
        client().connect(parked.id).use { pipe ->
            pipe.outputStream.write(payload)
            assertArrayEquals(payload, pipe.inputStream.readNBytes(payload.size))
        }
        echoed.join(5_000)
    }

    /** TLS client, trusting any certificate and noting its fingerprint, straight over the pipe. */
    private fun tlsOverPipe(pipe: RelayPipe, seen: Array<String?>): SSLSocket {
        val trustAndNote = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = throw UnsupportedOperationException()
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                seen[0] = Fingerprint.of(chain[0].encoded)
            }
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        val context = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trustAndNote), null) }
        return (context.socketFactory.createSocket(PipeSocket(pipe), "openplay.invalid", 0, true) as SSLSocket).apply {
            startHandshake()
        }
    }

    /** The pipe dressed as a connected socket, for the JDK's TLS (as core-net does for a fed stream). */
    private class PipeSocket(private val pipe: RelayPipe) : Socket() {
        @Volatile
        private var closed = false

        override fun getInputStream(): InputStream = pipe.inputStream
        override fun getOutputStream(): OutputStream = pipe.outputStream
        override fun isConnected() = true
        override fun isClosed() = closed
        override fun getInetAddress(): InetAddress = InetAddress.getLoopbackAddress()
        override fun getPort() = 0
        override fun setSoTimeout(timeout: Int) = Unit
        override fun getSoTimeout() = 0
        override fun setSoLinger(on: Boolean, linger: Int) = Unit
        override fun shutdownInput() = Unit
        override fun shutdownOutput() = Unit
        override fun close() {
            closed = true
            pipe.abort()
        }
    }
}
