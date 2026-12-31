package org.openplay.core.reach

import org.openplay.core.net.FedStream
import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.ConnectException
import java.net.InetSocketAddress
import java.net.NoRouteToHostException
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLException
import javax.net.ssl.SSLSocket

/**
 * Talks to one relay: park as a receiver ([park]) or use an ID as a sender
 * ([connect]). A port of `ReachClient` in `crates/net/openplay-reach/src/client.rs`.
 * Blocking: call it off the main thread.
 *
 * The relay is checked like a browser checks a site: TLS with the system's
 * trusted certificates ([ssl], by default `SSLContext.getDefault()`) and the
 * name in the certificate. That only protects the ID on its way; the relay is not
 * trusted with anything else. The pipe it gives is to *somebody*, and only the
 * code exchange inside it shows that it is the right receiver: run TLS on top,
 * unpinned, and always the code (no remembered device over Reach).
 */
class ReachClient(
    val relay: RelayAddress,
    private val ssl: SSLContext? = null,
) {
    /** Receiver: asks for an ID. Call [Parked.paired] at once, and keep it running. */
    fun park(): Parked = exchange(Relay.PARK_PATH) { ws ->
        when (val message = nextMessage(ws)) {
            // A huge number would overflow whoever adds it to the time of day.
            is RelayMessage.Parked -> {
                if (message.ttlSecs > Relay.MAX_ID_TTL_SECS.toULong()) throw ReachException(ReachError.PROTOCOL)
                val id = ReachId.parse(message.id) ?: throw ReachException(ReachError.PROTOCOL)
                Parked(ws, id, message.ttlSecs.toLong())
            }
            is RelayMessage.Error -> throw ReachException(ReachError.of(message.refusal))
            is RelayMessage.Paired -> throw ReachException(ReachError.PROTOCOL)
        }
    }

    /**
     * Sender: uses [id]. This consumes it at the relay, whatever happens later.
     * The result is a pipe to somebody; only the code exchange shows who.
     */
    fun connect(id: ReachId): RelayPipe = exchange(Relay.CONNECT_PATH) { ws ->
        try {
            ws.sendText(ConnectRequest.encode(id))
        } catch (e: IOException) {
            throw ReachException(ReachError.CLOSED, cause = e)
        }
        when (val message = nextMessage(ws)) {
            is RelayMessage.Paired -> if (message.value) RelayPipe(ws) else throw ReachException(ReachError.PROTOCOL)
            is RelayMessage.Error -> throw ReachException(ReachError.of(message.refusal))
            is RelayMessage.Parked -> throw ReachException(ReachError.PROTOCOL)
        }
    }

    /**
     * Dials, does TLS and the upgrade to [path], and runs [action], all within
     * [ANSWER_TIMEOUT_MS] as in Rust; else the socket is closed and this throws
     * [ReachError.TIMEOUT]. An alarm, not a socket timeout alone: a relay
     * trickling bytes would restart that one for ever. On any failure the socket
     * is closed.
     */
    private fun <T> exchange(path: String, action: (ClientWebSocket) -> T): T {
        val raw = Socket()
        val late = AtomicBoolean(false)
        val alarm = TIMERS.schedule({
            late.set(true)
            closeQuietly(raw)
        }, ANSWER_TIMEOUT_MS.toLong(), TimeUnit.MILLISECONDS)
        try {
            val ws = try {
                raw.tcpNoDelay = true // handshakes are many small writes
                raw.soTimeout = SILENCE_LIMIT_MS
                raw.connect(InetSocketAddress(relay.host, relay.port), ANSWER_TIMEOUT_MS)
                val socket = if (relay.secure) tls(raw) else raw
                val host = if (relay.toText().endsWith(":${relay.port}")) "${relay.hostForUrl}:${relay.port}" else relay.hostForUrl
                ClientWebSocket.open(socket, socket.getInputStream(), socket.getOutputStream(), host, path, Relay.MAX_FRAME_BYTES, raw = raw)
            } catch (e: IOException) {
                // Plain words for the screen, with the address the person typed. The failure's
                // own message and trace can hold text the relay sent, so neither goes on.
                throw ReachException(ReachError.UNREACHABLE, "${relay.toText()}: ${why(e)}. $CHECK_RELAY")
            }
            return action(ws)
        } catch (e: Exception) {
            closeQuietly(raw)
            if (late.get()) throw ReachException(ReachError.TIMEOUT)
            if (e is SocketTimeoutException || (e.cause is SocketTimeoutException)) throw ReachException(ReachError.TIMEOUT)
            throw e
        } finally {
            alarm.cancel(false)
        }
    }

    private fun tls(raw: Socket): Socket {
        val context = ssl ?: SSLContext.getDefault()
        return (context.socketFactory.createSocket(raw, relay.host, relay.port, true) as SSLSocket).apply {
            // The JDK checks the name in the certificate only when asked to.
            sslParameters = sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
            enabledProtocols = supportedProtocols.filter { it == "TLSv1.3" || it == "TLSv1.2" }.toTypedArray()
            startHandshake()
        }
    }

    companion object {
        /** Time for the relay to accept and give its first answer, which is late on purpose for a wrong ID. */
        const val ANSWER_TIMEOUT_MS = 20_000

        /** A parked receiver hears a ping every 30 s; after three missed, the relay is gone. */
        const val SILENCE_LIMIT_MS = (Relay.PING_INTERVAL_SECS * 3 * 1000).toInt()

        private val TIMERS = Executors.newSingleThreadScheduledExecutor { r ->
            Thread(r, "openplay-reach-timers").apply { isDaemon = true }
        }

        /** The end of every [ReachError.UNREACHABLE] message. No full stop: more may follow it. */
        internal const val CHECK_RELAY = "Check the address and that the relay is running"

        /** What went wrong while reaching a relay, for a person: never a class name. */
        internal fun why(e: IOException): String = when {
            e is UnknownHostException -> "there is no such name"
            e is SocketTimeoutException -> "it did not answer in time"
            e is NoRouteToHostException -> "there is no network route to it"
            // Android and the JDK both give ConnectException for more than a refusal.
            e is ConnectException && e.message.orEmpty().contains("refused", ignoreCase = true) -> "the connection was refused"
            e is SSLException -> "a secure connection could not be made"
            else -> "the connection did not work"
        }

        private fun closeQuietly(socket: Socket) {
            try {
                socket.close()
            } catch (_: IOException) {
            }
        }

        /**
         * The next control message. Pings in between show that the relay is alive;
         * [SILENCE_LIMIT_MS] of nothing at all, a close, or the end, is [ReachError.CLOSED].
         */
        internal fun nextMessage(ws: ClientWebSocket): RelayMessage {
            while (true) {
                val message = try {
                    ws.next()
                } catch (e: IOException) {
                    throw ReachException(ReachError.CLOSED, cause = e)
                } ?: throw ReachException(ReachError.CLOSED)
                when (message.opcode) {
                    ClientWebSocket.OP_TEXT -> {
                        val text = try {
                            message.text()
                        } catch (e: IOException) {
                            throw ReachException(ReachError.PROTOCOL, cause = e)
                        }
                        return RelayMessage.decode(text) ?: throw ReachException(ReachError.PROTOCOL)
                    }
                    ClientWebSocket.OP_PING, ClientWebSocket.OP_PONG -> {}
                    ClientWebSocket.OP_CLOSE -> throw ReachException(ReachError.CLOSED)
                    else -> throw ReachException(ReachError.PROTOCOL)
                }
            }
        }
    }
}

/**
 * A receiver waiting at the relay. Closing it makes the ID invalid.
 *
 * Call [paired] at once and keep it running: only then are the relay's pings
 * answered, and the relay drops a receiver which does not answer.
 */
class Parked internal constructor(private val ws: ClientWebSocket, val id: ReachId, val ttlSecs: Long) : Closeable {
    /**
     * Waits for the sender, answering pings. The ID is used up when this returns,
     * in every case, so park again for the next sender. Throws
     * [ReachError.EXPIRED] when the time is over.
     */
    fun paired(): RelayPipe {
        try {
            return when (val message = ReachClient.nextMessage(ws)) {
                is RelayMessage.Paired -> if (message.value) RelayPipe(ws) else throw ReachException(ReachError.PROTOCOL)
                is RelayMessage.Error -> throw ReachException(ReachError.of(message.refusal))
                is RelayMessage.Parked -> throw ReachException(ReachError.PROTOCOL)
            }
        } catch (e: ReachException) {
            ws.abort()
            throw e
        }
    }

    override fun close() = ws.close()

    override fun toString(): String = "Parked($id)"
}

/**
 * One end of a pipe through the relay, as a byte stream: what is written goes in
 * binary frames, what the other side wrote comes out. The relay can read and
 * change what it carries, so run TLS on top of it, never plain data. A port of
 * `RelayStream` in `stream.rs`. One thread may read while another writes.
 *
 * A receiver hands it to its signaling server with `SignalingServer.feed`
 * (it is a [FedStream]), which serves it like a TCP connection, marked as
 * relayed so that the gate asks for Allow and the code every time.
 */
class RelayPipe internal constructor(private val ws: ClientWebSocket) : Closeable, FedStream {
    init {
        // From here the inner connection's own keepalives and limits apply, as in Rust.
        ws.setSilenceLimit(0)
    }

    override val inputStream: InputStream = object : InputStream() {
        private var unread = ByteArray(0)
        private var at = 0
        private var ended = false

        override fun read(): Int {
            val one = ByteArray(1)
            return if (read(one, 0, 1) < 0) -1 else one[0].toInt() and 0xFF
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (len == 0) return 0
            // An empty frame is not passed on: reading nothing means the end.
            while (at == unread.size) {
                if (ended) return -1
                val message = ws.next()
                when (message?.opcode) {
                    ClientWebSocket.OP_BINARY -> {
                        unread = message.payload
                        at = 0
                    }
                    ClientWebSocket.OP_PING, ClientWebSocket.OP_PONG -> {}
                    null, ClientWebSocket.OP_CLOSE -> {
                        ended = true
                        return -1
                    }
                    else -> throw IOException("The relay sent text inside the pipe")
                }
            }
            val n = minOf(len, unread.size - at)
            System.arraycopy(unread, at, b, off, n)
            at += n
            return n
        }

        override fun available(): Int = unread.size - at

        override fun close() = this@RelayPipe.close()
    }

    override val outputStream: OutputStream = object : OutputStream() {
        override fun write(b: Int) = write(byteArrayOf(b.toByte()), 0, 1)

        override fun write(b: ByteArray, off: Int, len: Int) {
            var at = off
            val end = off + len
            while (at < end) {
                val piece = minOf(end - at, MAX_WRITE)
                ws.send(ClientWebSocket.OP_BINARY, b, at, piece)
                at += piece
            }
        }

        override fun close() = this@RelayPipe.close()
    }

    override fun close() = ws.close()

    /** Closes the socket to the relay at once, with no goodbye: never waits on a writer. */
    override fun abort() = ws.abort()

    private companion object {
        /** Biggest piece written as one frame. A TLS record is a little over 16 KiB at most. */
        const val MAX_WRITE = 32 * 1024
    }
}
