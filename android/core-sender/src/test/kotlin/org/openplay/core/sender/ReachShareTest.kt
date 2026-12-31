package org.openplay.core.sender

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.net.FedStream
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.reach.ReachTarget
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * The sender's side of a share through a relay: which ICE servers, and TLS over a
 * pipe against core-net's server. The relay itself is in core-reach's tests.
 */
class ReachShareTest {
    private fun typed(stun: String) = ReceiverTarget.Reach(ReachTarget.typed("relay.example.org", "01ab01cd01h", stun))

    @Test
    fun `a share on this network has no ICE server, and through a relay only a typed one`() {
        assertEquals(emptyList<String>(), ReceiverTarget.Manual.parse("192.168.1.20")!!.iceServers)
        val found = ReceiverTarget.Discovered.fromAdvert("a", "A", "AB".repeat(32), listOf("192.168.1.20"), 7290)!!
        assertEquals(emptyList<String>(), found.iceServers)
        assertEquals(emptyList<String>(), typed("").iceServers)
        assertEquals(listOf("stun:stun.example.org:3478"), typed("stun.example.org").iceServers)
    }

    /** Two byte streams with nothing of a socket to be seen. */
    private class Pipe(private val socket: Socket) : FedStream {
        override val inputStream: InputStream = socket.getInputStream()
        override val outputStream: OutputStream = socket.getOutputStream()
        override fun abort() = socket.close()
    }

    private fun pipes(): kotlin.Pair<FedStream, FedStream> = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use {
        val one = Socket(it.inetAddress, it.localPort)
        Pipe(one) to Pipe(it.accept())
    }

    @Test
    fun `TLS and signaling cross a pipe, and the certificate seen is the receiver's`() {
        val identity = ReceiverIdentity.generate()
        val events = LinkedBlockingQueue<ServerEvent>(8)
        SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start().use { server ->
            val (near, far) = pipes()
            assertTrue(server.feed(far))
            SignalingConnection.over(near).use { connection ->
                assertEquals(identity.fingerprint, connection.fingerprint)
                val request = SignalingMessage.SessionRequest(
                    "id", "Phone", 3u, Capabilities(listOf("h264"), emptyList(), null, 30u, false), false,
                )
                assertTrue(connection.send(request))
                val got = events.poll(10, TimeUnit.SECONDS) as ServerEvent.Message
                assertTrue(got.viaFeed)
                assertEquals(request, got.message)
                got.reply.send(SignalingMessage.SessionReject(RejectReason.BUSY))
                assertEquals(
                    SignalingConnection.Incoming.Message(SignalingMessage.SessionReject(RejectReason.BUSY)),
                    connection.poll(10_000),
                )
            }
        }
    }

    @Test
    fun `a pipe on which nobody answers is given up`() {
        val (near, _) = pipes()
        val failed = runCatching { SignalingConnection.over(near, handshakeMs = 300) }.exceptionOrNull()
        assertTrue(failed?.message.orEmpty().startsWith("could not reach the receiver through the relay"), "$failed")
    }
}
