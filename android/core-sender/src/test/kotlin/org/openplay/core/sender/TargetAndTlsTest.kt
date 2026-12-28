package org.openplay.core.sender

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.protocol.checkName
import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * [ReceiverTarget] parsing and name cleaning, [Fingerprint] against fixtures/crypto, [InstallId], and the pinned
 * and unpinned TLS connection against core-net's Kotlin signaling server.
 */
class TargetAndTlsTest {
    private val fp = "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99"
    private var server: SignalingServer? = null

    @AfterEach
    fun stop() {
        server?.close()
    }

    @Test
    fun `a discovered receiver needs a valid fingerprint, an address and a port`() {
        assertNotNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", fp, listOf("192.168.1.5"), 7290))
        assertNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", null, listOf("192.168.1.5"), 7290))
        assertNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", fp.dropLast(3), listOf("192.168.1.5"), 7290))
        assertNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", fp.replace('A', 'G'), listOf("192.168.1.5"), 7290))
        assertNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", fp, emptyList(), 7290))
        assertNull(ReceiverTarget.Discovered.fromAdvert("Board", "Board", fp, listOf("192.168.1.5"), 0))
        val lower = ReceiverTarget.Discovered.fromAdvert("Board", null, Fingerprint.normalise(fp), listOf("a", "a", "b"), 7290)!!
        assertEquals(fp, lower.fingerprint)
        assertEquals(listOf(HostPort("a", 7290), HostPort("b", 7290)), lower.addresses)
    }

    @Test
    fun `an advertised name is cleaned, and an empty one falls back to the instance`() {
        val t = ReceiverTarget.Discovered.fromAdvert("Kitchen", "\u202EmooR\u200B gniviL\n", fp, listOf("h"), 1)!!
        assertEquals("mooR gniviL", t.name)
        assertEquals("Kitchen", ReceiverTarget.Discovered.fromAdvert("Kitchen", "\u200B\u200B", fp, listOf("h"), 1)!!.name)
        assertEquals(64, ReceiverTarget.Discovered.fromAdvert("K", "x".repeat(100), fp, listOf("h"), 1)!!.name.length)
    }

    @Test
    fun `an address typed by hand parses, with the default port`() {
        assertEquals(HostPort("192.168.1.9", 7290), ReceiverTarget.Manual.parse(" 192.168.1.9 ")!!.address)
        assertEquals(HostPort("10.0.2.2", 7300), ReceiverTarget.Manual.parse("10.0.2.2:7300")!!.address)
        assertEquals(HostPort("fe80::1", 7290), ReceiverTarget.Manual.parse("fe80::1")!!.address)
        assertEquals(HostPort("fe80::1", 9), ReceiverTarget.Manual.parse("[fe80::1]:9")!!.address)
        for (bad in listOf("", " ", "a b", "host:0", "host:70000", "host:x", "[::1", "[::1]x", "http://x", "user@host")) {
            assertNull(ReceiverTarget.Manual.parse(bad), bad)
        }
    }

    @Test
    fun `the display name is sanitised so the receiver never refuses it`() {
        assertEquals("Pixel 9", SenderName.sanitise("Pixel 9"))
        assertEquals("PixelWARN forged", SenderName.sanitise("Pixel\nWARN forged"))
        assertEquals("evil", SenderName.sanitise("\u202Eevil\u200B"))
        assertEquals(SenderName.FALLBACK, SenderName.sanitise("   "))
        assertEquals(SenderName.FALLBACK, SenderName.sanitise(""))
        val long = SenderName.sanitise("é".repeat(80))
        assertEquals(64, long.codePointCount(0, long.length))
        for (n in listOf("Pixel\u0000", "a\uD800b", "\uFEFF", "x".repeat(300))) checkName("display_name", SenderName.sanitise(n))
    }

    @Test
    fun `fingerprints match Rust's certificate_fingerprint vectors`() {
        val dir = System.getProperty("openplay.fixtures")
        val root = Json.parseToJsonElement(File(dir, "crypto/certificate_fingerprint.json").readText()).jsonObject
        var n = 0
        for (case in root["cases"]!!.jsonArray.map { it.jsonObject }) {
            val hex = case["der_hex"]?.jsonPrimitive?.content ?: continue
            val der = hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
            assertEquals(case["fingerprint"]!!.jsonPrimitive.content, Fingerprint.of(der))
            assertEquals(case["normalised"]!!.jsonPrimitive.content, Fingerprint.normalise(Fingerprint.of(der)))
            assertTrue(Fingerprint.isValid(Fingerprint.of(der)))
            n++
        }
        assertEquals(3, n)
    }

    @Test
    fun `the install id is made once and kept`(@TempDir dir: Path) {
        val path = dir.resolve("openplay/sender-id")
        val id = InstallId.loadOrCreate(path, FakePairing())
        assertTrue(Regex("openplay-[0-9a-f]{32}").matches(id), id)
        Files.writeString(path, "openplay-kept\n")
        assertEquals("openplay-kept", InstallId.loadOrCreate(path, FakePairing()))
    }

    private fun kotlinReceiver(dir: Path): Pair<ReceiverIdentity, LinkedBlockingQueue<ServerEvent>> {
        val identity = ReceiverIdentity.loadOrGenerate(dir)
        val events = LinkedBlockingQueue<ServerEvent>(16)
        server = SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start()
        return identity to events
    }

    @Test
    fun `a discovered receiver is reached only with the advertised certificate`(@TempDir dir: Path) {
        val (identity, events) = kotlinReceiver(dir)
        val port = server!!.port
        val good = ReceiverTarget.Discovered.fromAdvert("r", "r", identity.fingerprint, listOf("127.0.0.1"), port)!!
        SignalingConnection.connect(good).use { c ->
            assertEquals(identity.fingerprint, c.fingerprint)
            assertTrue(c.send(SignalingMessage.Ping(1u)))
            val e = events.poll(5, TimeUnit.SECONDS) as ServerEvent.Message
            assertEquals(SignalingMessage.Ping(1u), e.message)
        }
        // Any other fingerprint: the TLS handshake fails, and no message reaches the server.
        val wrong = ReceiverTarget.Discovered.fromAdvert("r", "r", fp, listOf("127.0.0.1"), port)!!
        assertThrows(IOException::class.java) { SignalingConnection.connect(wrong) }
        assertNull(events.poll(500, TimeUnit.MILLISECONDS)?.takeIf { it is ServerEvent.Message })
    }

    @Test
    fun `a receiver added by address connects unpinned and records the certificate it saw`(@TempDir dir: Path) {
        val (identity, _) = kotlinReceiver(dir)
        SignalingConnection.connect(ReceiverTarget.Manual(HostPort("127.0.0.1", server!!.port))).use { c ->
            assertEquals(identity.fingerprint, c.fingerprint)
        }
    }

    @Test
    fun `messages from the receiver arrive in order, then Closed for good`(@TempDir dir: Path) {
        val (identity, events) = kotlinReceiver(dir)
        val target = ReceiverTarget.Discovered.fromAdvert("r", "r", identity.fingerprint, listOf("127.0.0.1"), server!!.port)!!
        SignalingConnection.connect(target).use { c ->
            c.send(SignalingMessage.Ping(7u))
            val e = events.poll(5, TimeUnit.SECONDS) as ServerEvent.Message
            e.reply.send(SignalingMessage.Pong(7u, 8u))
            e.reply.send(SignalingMessage.IceComplete)
            assertEquals(SignalingConnection.Incoming.Message(SignalingMessage.Pong(7u, 8u)), c.poll(5000))
            assertEquals(SignalingConnection.Incoming.Message(SignalingMessage.IceComplete), c.poll(5000))
            server!!.close()
            assertEquals(SignalingConnection.Incoming.Closed, c.poll(5000))
            assertEquals(SignalingConnection.Incoming.Closed, c.poll(10))
            server = null
        }
    }
}
