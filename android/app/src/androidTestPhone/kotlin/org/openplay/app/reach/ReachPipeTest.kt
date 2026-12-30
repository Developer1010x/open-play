package org.openplay.app.reach

import android.test.InstrumentationTestCase
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.openplay.core.net.FedStream
import org.openplay.core.net.ReceiverIdentity
import org.openplay.core.net.ServerEvent
import org.openplay.core.net.SignalingServer
import org.openplay.core.protocol.Capabilities
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.sender.SignalingConnection
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory

/**
 * Reach on a device: both ends of TLS run through Android's TLS provider over a
 * stream which is not a socket, as a pipe through a relay is not; and libwebrtc
 * takes the STUN form the app gives it. Nothing leaves the device.
 */
class ReachPipeTest : InstrumentationTestCase() {
    /** Two byte streams with nothing of a socket to be seen. */
    private class Pipe(private val socket: Socket) : FedStream {
        override val inputStream: InputStream = socket.getInputStream()
        override val outputStream: OutputStream = socket.getOutputStream()
        override fun abort() = socket.close()
    }

    fun testTlsAndSignalingCrossAPipe() {
        val identity = ReceiverIdentity.generate()
        val events = LinkedBlockingQueue<ServerEvent>(8)
        SignalingServer.bind(identity.sslContext(), 0, events, InetAddress.getLoopbackAddress()).start().use { server ->
            val ends = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use {
                val one = Socket(it.inetAddress, it.localPort)
                Pipe(one) to Pipe(it.accept())
            }
            assertTrue(server.feed(ends.second))
            SignalingConnection.over(ends.first).use { connection ->
                assertEquals(identity.fingerprint, connection.fingerprint)
                val request = SignalingMessage.SessionRequest(
                    "id", "Phone", 3u, Capabilities(listOf("h264"), emptyList(), null, 30u, false), false,
                )
                assertTrue(connection.send(request))
                val got = events.poll(10, TimeUnit.SECONDS) as ServerEvent.Message
                assertTrue(got.viaFeed)
                assertEquals(request, got.message)
                val reply = SignalingMessage.SessionReject(RejectReason.BUSY)
                got.reply.send(reply)
                assertEquals(SignalingConnection.Incoming.Message(reply), connection.poll(10_000))
            }
        }
    }

    fun testLibwebrtcTakesTheStunForm() {
        PeerConnectionFactory.initialize(
            PeerConnectionFactory.InitializationOptions.builder(instrumentation.targetContext).createInitializationOptions(),
        )
        val factory = PeerConnectionFactory.builder().createPeerConnectionFactory()
        // A name which cannot exist, and no offer is made: nothing is contacted.
        val server = PeerConnection.IceServer.builder("stun:stun.invalid:3478").createIceServer()
        val connection = factory.createPeerConnection(PeerConnection.RTCConfiguration(listOf(server)), Observer())
        assertNotNull(connection)
        connection!!.dispose()
        factory.dispose()
    }

    private class Observer : PeerConnection.Observer {
        override fun onSignalingChange(state: PeerConnection.SignalingState) = Unit
        override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) = Unit
        override fun onIceConnectionReceivingChange(receiving: Boolean) = Unit
        override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) = Unit
        override fun onIceCandidate(candidate: org.webrtc.IceCandidate) = Unit
        override fun onIceCandidatesRemoved(candidates: Array<out org.webrtc.IceCandidate>) = Unit
        override fun onAddStream(stream: org.webrtc.MediaStream) = Unit
        override fun onRemoveStream(stream: org.webrtc.MediaStream) = Unit
        override fun onDataChannel(channel: org.webrtc.DataChannel) = Unit
        override fun onRenegotiationNeeded() = Unit
    }
}
