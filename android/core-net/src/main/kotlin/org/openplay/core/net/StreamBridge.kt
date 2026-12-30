package org.openplay.core.net

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/**
 * A connected TCP socket whose bytes are those of a [FedStream]: how TLS is laid
 * over a pipe through a Reach relay, by the signaling server (`feed`) and by the
 * sender's share.
 *
 * A real socket, on the loopback address, because Android's TLS provider
 * (Conscrypt) reads and writes the socket's file descriptor and never its
 * streams: a `Socket` made up around two streams fails the handshake there
 * (seen on an API 27 emulator; `ReachPipeTest` in the app). The desktop JDK
 * takes such a socket, so no JVM test can show it.
 *
 * What crosses it is what crosses the relay: ciphertext. The listener takes only
 * the connection this function itself makes (checked by its source port), and is
 * closed before this returns, so no other program on the device gets the pipe.
 *
 * Closing the socket ends the stream: at once after `setSoLinger(true, 0)` (how
 * the server kills a connection), else once what was written has gone out. The
 * stream ending or failing ends the socket. Throws [IOException] if the socket
 * cannot be made, and has then aborted [stream].
 */
fun bridge(stream: FedStream): Socket {
    val near = Bridged(stream)
    val far: Socket
    try {
        ServerSocket(0, 4, InetAddress.getLoopbackAddress()).use { listener ->
            val deadline = System.nanoTime() + CONNECT_MS * 1_000_000L
            near.connect(InetSocketAddress(listener.inetAddress, listener.localPort), CONNECT_MS)
            far = ownConnection(listener, near, deadline)
        }
        near.tcpNoDelay = true
        far.tcpNoDelay = true
    } catch (e: IOException) {
        abortQuietly(stream)
        closeQuietly(near)
        throw e
    }
    thread(isDaemon = true, name = "openplay-bridge-out") {
        try {
            copy(far.getInputStream(), stream.outputStream)
        } catch (_: IOException) {
        } finally {
            abortQuietly(stream)
            closeQuietly(far)
        }
    }
    thread(isDaemon = true, name = "openplay-bridge-in") {
        try {
            copy(stream.inputStream, far.getOutputStream())
            // The other end is done; what it sent is still read at `near`.
            far.shutdownOutput()
        } catch (_: IOException) {
            closeQuietly(far)
        }
    }
    return near
}

private const val CONNECT_MS = 2_000

/** How long a gently closed bridge may take to send what is left before the stream is cut. */
private const val DRAIN_MS = 2_000L

private val TIMER = Executors.newSingleThreadScheduledExecutor { r ->
    Thread(r, "openplay-bridge-timer").apply { isDaemon = true }
}

/**
 * The connection [near] made, and no other: another program may connect to the
 * port first. Gives up at [deadline] (a [System.nanoTime]), however many others
 * keep coming.
 */
internal fun ownConnection(listener: ServerSocket, near: Socket, deadline: Long): Socket {
    while (true) {
        val left = (deadline - System.nanoTime()) / 1_000_000
        if (left <= 0) throw SocketTimeoutException("the bridge's own connection did not come")
        listener.soTimeout = left.toInt()
        val accepted = listener.accept()
        if (accepted.port == near.localPort && accepted.inetAddress == near.localAddress) return accepted
        closeQuietly(accepted)
    }
}

private fun copy(from: InputStream, to: OutputStream) {
    val buffer = ByteArray(16 * 1024)
    while (true) {
        val n = from.read(buffer)
        if (n < 0) return
        to.write(buffer, 0, n)
        to.flush()
    }
}

private fun closeQuietly(socket: Socket) {
    try {
        socket.close()
    } catch (_: IOException) {
    }
}

internal fun abortQuietly(stream: FedStream) {
    try {
        stream.abort()
    } catch (_: Exception) {
    }
}

private class Bridged(private val stream: FedStream) : Socket() {
    @Volatile
    private var killed = false

    override fun setSoLinger(on: Boolean, linger: Int) {
        if (on && linger == 0) killed = true
        super.setSoLinger(on, linger)
    }

    override fun close() {
        super.close()
        if (killed) {
            abortQuietly(stream)
        } else {
            TIMER.schedule({ abortQuietly(stream) }, DRAIN_MS, TimeUnit.MILLISECONDS)
        }
    }
}
