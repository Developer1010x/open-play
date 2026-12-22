package org.openplay.core.reach

import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import org.openplay.core.net.Fingerprint
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.RejectReason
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
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager
import kotlin.concurrent.thread

/**
 * The Kotlin client against the real Rust relay (`tools/openplay-relay`) and the
 * real Rust Reach client (`crates/net/openplay-reach/examples/reach_probe.rs`),
 * on 127.0.0.1:
 *
 * - a Kotlin receiver parks; the Rust sender uses the ID, runs unpinned TLS and
 *   the signaling client through the pipe, and its `SessionRequest` reaches the
 *   real `core-net` SignalingServer (where the gate sits), which answers;
 * - a Rust receiver parks (the real `SignalingServer`, fed the pipe); a Kotlin
 *   sender uses the ID, runs unpinned TLS and WebSocket through the pipe, and its
 *   `SessionRequest` reaches the Rust server, which answers.
 *
 * Skipped unless `-Popenplay.rustRelay` and `-Popenplay.rustReachProbe` name the
 * built binaries; `scripts/android-reach-interop` builds both and runs this class.
 *
 * Inside the pipe the tests carry the inner TLS to an ordinary socket with a
 * byte bridge (see [bridge]). That is a test device: core-net's server takes
 * TCP connections only, and a bridge in an app would give every relayed sender
 * the same address. Feeding a pipe to the server is left to #200.
 */
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class RustRelayInteropTest {
    private val relayBinary = System.getProperty("openplay.rustRelay").orEmpty()
    private val probe = System.getProperty("openplay.rustReachProbe").orEmpty()
    private lateinit var relayProcess: Process
    private lateinit var relayUrl: String
    private val relayLog = StringBuffer()

    @BeforeAll
    fun startRelay() {
        assumeTrue(relayBinary.isNotEmpty() && probe.isNotEmpty(), "set -Popenplay.rustRelay and -Popenplay.rustReachProbe")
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
    fun `a Kotlin receiver parks, and the Rust sender's request reaches the receiver's server`() {
        val identity = ReceiverIdentity.generate()
        val events = LinkedBlockingQueue<ServerEvent>(64)
        SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start().use { server ->
            val parked = client().park()
            assertTrue(parked.ttlSecs in 1..Relay.MAX_ID_TTL_SECS)
            thread(isDaemon = true, name = "parked") {
                val pipe = parked.paired()
                bridge(pipe, Socket(InetAddress.getLoopbackAddress(), server.port))
            }
            val lines = runProbe("sender", relayUrl, parked.id.toText())
            val seen = mutableListOf<String>()
            lines.until("CONNECTED", seen)
            // Unpinned, the Rust sender saw the Kotlin receiver's own certificate through the relay.
            assertEquals(identity.fingerprint, lines.until("FINGERPRINT ", seen))
            val sent = lines.until("SENT ", seen)

            val event = generateSequence { events.poll(15, TimeUnit.SECONDS) }
                .filterIsInstance<ServerEvent.Message>().first()
            val request = event.message as SignalingMessage.SessionRequest
            assertFalse(request.paired, "over a relay nothing is remembered")
            // What Kotlin decoded, written again by Kotlin, is byte for byte what Rust sent.
            assertEquals(sent, SignalingCodec.encode(request))
            event.reply.send(SignalingMessage.SessionReject(RejectReason.BUSY))

            assertEquals("""{"type":"session_reject","reason":"busy"}""", lines.until("RECEIVED ", seen))
            assertEquals("0", lines.until("EXIT ", seen))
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
        val inner = tlsThroughBridge(pipe, seenFingerprint)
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

    /** TLS client, trusting any certificate and noting its fingerprint, over the pipe. */
    private fun tlsThroughBridge(pipe: RelayPipe, seen: Array<String?>): SSLSocket {
        val local = ServerSocket(0, 1, InetAddress.getLoopbackAddress())
        thread(isDaemon = true) { local.use { bridge(pipe, it.accept()) } }
        val trustAndNote = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = throw UnsupportedOperationException()
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                seen[0] = Fingerprint.of(chain[0].encoded)
            }
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        val context = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trustAndNote), null) }
        return (context.socketFactory.createSocket(InetAddress.getLoopbackAddress(), local.localPort) as SSLSocket).apply {
            soTimeout = 15_000
            startHandshake()
        }
    }

    /** Copies bytes between [pipe] and [socket], both ways, until either ends. */
    private fun bridge(pipe: RelayPipe, socket: Socket) {
        fun copy(from: InputStream, to: OutputStream) {
            try {
                from.copyTo(to, 16 * 1024)
            } catch (_: java.io.IOException) {
            } finally {
                pipe.close()
                socket.close()
            }
        }
        thread(isDaemon = true) { copy(socket.getInputStream(), pipe.outputStream) }
        copy(pipe.inputStream, socket.getOutputStream())
    }
}
