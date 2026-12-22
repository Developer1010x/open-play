package org.openplay.core.net

import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.SignalingMessage
import java.io.File
import java.net.InetAddress
import java.nio.file.Path
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * The real Rust client (`crates/net/openplay-signaling/examples/pinned_probe.rs`:
 * `SignalingClient` with `client_config_pinned`) against this server.
 *
 * Skipped unless `-Popenplay.rustProbe=<path to the built example>` is given;
 * `scripts/android-net-interop` builds it and runs this class.
 */
class RustClientInteropTest {
    private val probe = System.getProperty("openplay.rustProbe").orEmpty()
    private val events = LinkedBlockingQueue<ServerEvent>(64)
    private lateinit var identity: ReceiverIdentity
    private lateinit var server: SignalingServer

    @BeforeEach
    fun start(@TempDir dir: Path) {
        assumeTrue(probe.isNotEmpty(), "set -Popenplay.rustProbe to run the Rust client against this server")
        identity = ReceiverIdentity.loadOrGenerate(dir)
        server = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start()
    }

    @AfterEach
    fun stop() {
        if (::server.isInitialized) server.close()
    }

    private fun runProbe(fingerprint: String): Pair<Int, List<String>> {
        val process = ProcessBuilder(File(probe).absolutePath, "127.0.0.1:${server.port}", fingerprint)
            .redirectErrorStream(true)
            .start()
        // Answer as the gate would refuse a second sender, so the probe gets a reply.
        val answer = Thread {
            val e = events.poll(10, TimeUnit.SECONDS) as? ServerEvent.Message ?: return@Thread
            received += e
            e.reply.send(SignalingMessage.SessionReject(RejectReason.BUSY))
        }.apply { start() }
        assertTrue(process.waitFor(30, TimeUnit.SECONDS), "the Rust probe did not finish")
        answer.join(11_000)
        val lines = process.inputStream.bufferedReader().readLines()
        println("pinned_probe ${fingerprint.take(11)}... exit=${process.exitValue()}")
        lines.forEach { println("  $it") }
        return process.exitValue() to lines
    }

    private val received = mutableListOf<ServerEvent.Message>()

    @Test
    fun `the Rust client connects pinned, and its request round-trips through the codec`() {
        println("server fingerprint ${identity.fingerprint}")
        val (exit, lines) = runProbe(identity.fingerprint)
        assertEquals(0, exit, lines.joinToString("\n"))
        assertTrue("CONNECTED" in lines)
        val sent = lines.single { it.startsWith("SENT ") }.removePrefix("SENT ")
        // What Kotlin decoded, written again by Kotlin, is byte for byte what Rust sent.
        val request = received.single().message as SignalingMessage.SessionRequest
        println("kotlin re-encoded ${SignalingCodec.encode(request)}")
        assertEquals(sent, SignalingCodec.encode(request))
        assertEquals("""RECEIVED {"type":"session_reject","reason":"busy"}""", lines.single { it.startsWith("RECEIVED ") })
    }

    @Test
    fun `the Rust client accepts the fingerprint in lower case without colons`() {
        val (exit, lines) = runProbe(Fingerprint.normalise(identity.fingerprint))
        assertEquals(0, exit, lines.joinToString("\n"))
    }

    @Test
    fun `the Rust client refuses a server whose certificate is not the pinned one`() {
        val wrong = ReceiverIdentity.generate().fingerprint
        val (exit, lines) = runProbe(wrong)
        assertEquals(2, exit, lines.joinToString("\n"))
        assertTrue(lines.single().startsWith("REFUSED "), lines.toString())
        assertTrue("CONNECTED" !in lines)
        // Nothing reached the gate.
        assertTrue(received.isEmpty())
        assertNull(events.poll(200, TimeUnit.MILLISECONDS) as? ServerEvent.Message)
    }
}
