package org.openplay.core.reach

import javax.net.ssl.SSLHandshakeException
import java.net.UnknownHostException
import java.net.SocketTimeoutException
import java.net.NoRouteToHostException
import java.net.ConnectException
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** The client against a scripted relay: each rule of `client.rs`, one by one. */
class ReachClientTest {
    private val id = ReachId.of("01AB-01CD-01H")

    @Test
    fun `abort closes the TCP socket, never the TLS socket over it`() {
        class Spy : java.net.Socket() {
            var closes = 0

            override fun close() {
                closes++
            }
        }
        FakeRelay { while (input.read() >= 0) Unit }.use { relay ->
            java.net.Socket("127.0.0.1", relay.address.port).use { real ->
                val tls = Spy()
                val tcp = Spy()
                val ws = ClientWebSocket.open(tls, real.getInputStream(), real.getOutputStream(), "relay", "/", 1024, raw = tcp)
                ws.abort()
                assertEquals(1, tcp.closes)
                assertEquals(0, tls.closes, "closing it can wait for a stuck writer")
            }
        }
    }

    @Test
    fun `a relay message never prints its ID`() {
        val printed = RelayMessage.Parked("01AB-01CD-01H", 900u).toString()
        assertEquals("Parked(id=<hidden>, ttlSecs=900)", printed)
    }

    @Test
    fun `parking gives the ID, and the pipe carries bytes both ways after pings`() {
        val done = CountDownLatch(1)
        FakeRelay {
            assertEquals("/park", path)
            text("""{"parked":{"id":"01ab-01cd-01h","ttl_secs":900}}""")
            frame(0x9, byteArrayOf(1, 2)) // a ping must be answered
            val (pong, payload) = read()
            assertEquals(0xA, pong)
            assertArrayEquals(byteArrayOf(1, 2), payload)
            text("""{"paired":true}""")
            frame(0x2, ByteArray(0)) // an empty frame is not the end
            frame(0x2, "hello".toByteArray())
            val (binary, back) = read()
            assertEquals(0x2, binary)
            assertEquals("world", String(back))
            frame(0x8, byteArrayOf(0x03, 0xE8.toByte()))
            done.countDown()
        }.use { relay ->
            val parked = relay.client().park()
            assertEquals(id, parked.id)
            assertEquals(900, parked.ttlSecs)
            assertEquals("Parked(ReachId(01…))", parked.toString())
            val pipe = parked.paired()
            assertEquals("hello", String(pipe.inputStream.readNBytes(5)))
            pipe.outputStream.write("world".toByteArray())
            assertTrue(done.await(5, TimeUnit.SECONDS))
            assertEquals(-1, pipe.inputStream.read())
            relay.noFailures()
        }
    }

    @Test
    fun `a TTL over a day, a malformed ID or paired at once is a protocol error`() {
        for (answer in listOf(
            """{"parked":{"id":"01AB-01CD-01H","ttl_secs":86401}}""",
            """{"parked":{"id":"01AB-01CD-01J","ttl_secs":900}}""",
            """{"paired":true}""",
            """{"parked":{"id":"01AB-01CD-01H"}}""",
        )) {
            FakeRelay { text(answer); read() }.use { relay ->
                val e = assertThrows(ReachException::class.java) { relay.client().park() }
                assertEquals(ReachError.PROTOCOL, e.error, answer)
            }
        }
        FakeRelay { text("""{"parked":{"id":"01AB-01CD-01H","ttl_secs":86400}}"""); read() }.use { relay ->
            assertEquals(86400, relay.client().park().ttlSecs)
        }
    }

    @Test
    fun `a sender sends the ID once and needs paired true`() {
        FakeRelay {
            assertEquals("/connect", path)
            val (opcode, request) = read()
            assertEquals(0x1, opcode)
            assertEquals("""{"id":"01AB-01CD-01H"}""", String(request))
            text("""{"paired":false}""")
            read()
        }.use { relay ->
            assertEquals(ReachError.PROTOCOL, assertThrows(ReachException::class.java) { relay.client().connect(id) }.error)
            relay.noFailures()
        }
    }

    @Test
    fun `refusals map to the errors Rust gives, and their texts say no ID`() {
        for ((wire, error) in listOf("no" to ReachError.UNKNOWN_ID, "busy" to ReachError.BUSY, "expired" to ReachError.EXPIRED)) {
            FakeRelay { read(); text("""{"error":"$wire"}"""); read() }.use { relay ->
                val e = assertThrows(ReachException::class.java) { relay.client().connect(id) }
                assertEquals(error, e.error)
                assertFalse(e.message!!.contains("01AB"), e.message)
            }
        }
    }

    @Test
    fun `a closed relay, text inside the pipe and an oversized frame end things`() {
        FakeRelay { read(); frame(0x8, ByteArray(0)) }.use { relay ->
            assertEquals(ReachError.CLOSED, assertThrows(ReachException::class.java) { relay.client().connect(id) }.error)
        }
        FakeRelay { read(); text("""{"paired":true}"""); text("not in a pipe") }.use { relay ->
            val pipe = relay.client().connect(id)
            assertThrows(IOException::class.java) { pipe.inputStream.read() }
        }
        FakeRelay { read(); text("""{"paired":true}"""); frame(0x2, ByteArray(65535), fin = false); frame(0x0, ByteArray(2)) }.use { relay ->
            val pipe = relay.client().connect(id)
            // The first frame is not finished, so the message only grows: refused at 64 KiB + 1.
            assertThrows(IOException::class.java) { pipe.inputStream.readNBytes(70_000) }
        }
    }

    @Test
    fun `a typed target connects once, and is made only from typed text`() {
        assertEquals(ReachTarget.NO_RELAY, assertThrows(IllegalArgumentException::class.java) { ReachTarget.typed("  ", "01AB-01CD-01H") }.message)
        assertEquals(ReachId.INVALID, assertThrows(IllegalArgumentException::class.java) { ReachTarget.typed("ws://127.0.0.1:1", "01AB-01CD-01J") }.message)
        assertEquals(
            "Not a relay address: it must start with wss://",
            assertThrows(IllegalArgumentException::class.java) { ReachTarget.typed("ws://192.168.1.2:1", "01AB-01CD-01H") }.message,
        )
        FakeRelay { read(); text("""{"paired":true}"""); read() }.use { relay ->
            val target = ReachTarget.typed(relay.address.toText(), "01ab 01cd 01h")
            assertFalse(target.toString().contains("01AB-01CD"))
            target.connect().close()
            val again = assertThrows(ReachException::class.java) { target.connect() }
            assertEquals(ReachError.USED, again.error)
            assertEquals("A Reach ID works only once. To cast again, ask for a new one", again.message)
        }
    }

    @Test
    fun `a relay that is not there is unreachable`() {
        val port = java.net.ServerSocket(0).use { it.localPort }
        val e = assertThrows(ReachException::class.java) { ReachClient(RelayAddress.parse("ws://127.0.0.1:$port")).park() }
        assertEquals(ReachError.UNREACHABLE, e.error)
        assertEquals(
            "Could not reach the relay at ws://127.0.0.1:$port: the connection was refused. " +
                "Check the address and that the relay is running",
            e.message,
        )
    }

    @Test
    fun `each way of not reaching a relay is plain words, never a class name`() {
        val secret = "text from elsewhere"
        val cases = listOf(
            ConnectException("Connection refused") to "the connection was refused",
            ConnectException("Network is unreachable") to "the connection did not work",
            SocketTimeoutException(secret) to "it did not answer in time",
            UnknownHostException(secret) to "there is no such name",
            NoRouteToHostException(secret) to "there is no network route to it",
            SSLHandshakeException(secret) to "a secure connection could not be made",
            IOException(secret) to "the connection did not work",
        )
        for ((failure, words) in cases) assertEquals(words, ReachClient.why(failure), failure.javaClass.simpleName)
    }
}
