package org.openplay.core.sender

import org.openplay.core.net.FedStream
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.SignalingMessage
import java.io.Closeable
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.util.Timer
import kotlin.concurrent.schedule
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLSocket

/**
 * One TLS WebSocket signaling connection to a receiver, the Kotlin side of
 * `SignalingClient` (`crates/net/openplay-signaling/src/client.rs`) and
 * `connect_to_receiver` (`casting/openplay/connect.rs`).
 *
 * Messages are read on a thread of their own into a queue ([poll]); every one is
 * decoded and validated with core-protocol's codec, and one that fails is
 * dropped (its kind of failure is logged, never its text). A WebSocket ping goes
 * out every 30 s, as the Linux sender sends (the old 120 s disconnect), and the
 * receiver's pings are answered.
 */
class SignalingConnection private constructor(
    private val ws: ClientWebSocket,
    /** The fingerprint of the certificate this connection was given. The code is bound to it. */
    val fingerprint: String,
    private val log: (String) -> Unit,
    /** Run before each ping: a pipe has no socket timeout of its own to do the silence limit. */
    private val whileIdle: () -> Unit = {},
) : SignalingLink, Closeable {
    /** What [poll] can give. */
    sealed interface Incoming {
        data class Message(val message: SignalingMessage) : Incoming

        /** The receiver closed the connection, or it broke. Nothing more will come. */
        data object Closed : Incoming
    }

    private val inbox = LinkedBlockingQueue<Incoming>()
    private val closed = AtomicBoolean(false)

    private fun start(): SignalingConnection {
        Thread(::readLoop, "openplay-signaling-read").apply { isDaemon = true }.start()
        Thread(::pingLoop, "openplay-signaling-ping").apply { isDaemon = true }.start()
        return this
    }

    /** Sends [message]; false if the connection is gone. */
    override fun send(message: SignalingMessage): Boolean {
        if (closed.get()) return false
        return try {
            ws.sendText(SignalingCodec.encode(message))
            true
        } catch (e: IOException) {
            log("signaling send failed: ${e.javaClass.simpleName}")
            false
        }
    }

    /** The next message, [Incoming.Closed] once the connection has ended, or null after [timeoutMs] of nothing. */
    override fun poll(timeoutMs: Long): Incoming? {
        val next = inbox.poll(timeoutMs, TimeUnit.MILLISECONDS)
        // Closed stays at the head, so every later poll sees it too.
        if (next == Incoming.Closed) inbox.offer(Incoming.Closed)
        return next
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        ws.close()
    }

    private fun readLoop() {
        try {
            while (true) {
                val frame = ws.next() ?: break
                when (frame.opcode) {
                    ClientWebSocket.OP_TEXT -> {
                        val message = try {
                            SignalingCodec.read(frame.text())
                        } catch (e: Exception) {
                            // A validation reason is a fixed sentence about a field, never its value.
                            val why = if (e is ValidationException) e.message else e.javaClass.simpleName
                            log("dropped a message that does not parse or validate: $why")
                            continue
                        }
                        inbox.offer(Incoming.Message(message))
                    }
                    ClientWebSocket.OP_CLOSE -> break
                    else -> {} // ping (answered by the reader), pong, binary: nothing to do
                }
            }
        } catch (e: IOException) {
            if (!closed.get()) log("signaling connection lost: ${e.javaClass.simpleName}")
        } finally {
            inbox.offer(Incoming.Closed)
            closed.set(true)
            ws.abort()
        }
    }

    private fun pingLoop() {
        while (!closed.get()) {
            try {
                Thread.sleep(PING_INTERVAL_MS)
            } catch (_: InterruptedException) {
                return
            }
            if (closed.get()) return
            whileIdle()
            try {
                ws.send(ClientWebSocket.OP_PING, ByteArray(0))
            } catch (_: IOException) {
                return
            }
        }
    }

    companion object {
        /** `MAX_MESSAGE_BYTES` (openplay-signaling lib.rs). */
        const val MAX_MESSAGE_BYTES = 64 * 1024
        const val PING_INTERVAL_MS = 30_000L

        /** Each address gets this long (`PER_ADDRESS_TIMEOUT`, connect.rs). */
        const val PER_ADDRESS_TIMEOUT_MS = 5_000

        /** `HANDSHAKE_TIMEOUT` (client.rs): TLS and the WebSocket upgrade. */
        const val HANDSHAKE_TIMEOUT_MS = 10_000

        /**
         * Longest silence after which the connection counts as lost. The receiver
         * pings every 30 s even while its prompt is up, so this is three missed pings.
         */
        const val SILENCE_LIMIT_MS = 95_000

        /**
         * Tries each address of [target] in turn and returns the first connection
         * that completes TLS (pinned for [ReceiverTarget.Discovered], unpinned for
         * [ReceiverTarget.Manual]) and the WebSocket upgrade.
         *
         * @throws IOException naming the last address's failure (never a certificate).
         */
        fun connect(target: ReceiverTarget, log: (String) -> Unit = {}): SignalingConnection {
            // The ID is used up here, whatever happens next; a ReachException says why it failed.
            if (target is ReceiverTarget.Reach) return over(target.reach.connect(), log)
            if (target.addresses.isEmpty()) throw IOException("the receiver has no reachable address")
            var last: String? = null
            for (address in target.addresses) {
                val (context, seen) = when (target) {
                    is ReceiverTarget.Discovered -> SenderTls.pinned(target.fingerprint)
                    is ReceiverTarget.Manual -> SenderTls.unpinned()
                    is ReceiverTarget.Reach -> error("handled above")
                }
                var raw: Socket? = null
                try {
                    raw = Socket().apply {
                        tcpNoDelay = true
                        connect(InetSocketAddress(address.host, address.port), PER_ADDRESS_TIMEOUT_MS)
                        soTimeout = HANDSHAKE_TIMEOUT_MS
                    }
                    val tls = context.socketFactory.createSocket(raw, address.host, address.port, true) as SSLSocket
                    tls.startHandshake()
                    val fingerprint = seen.fingerprint ?: throw IOException("the receiver showed no certificate")
                    val ws = ClientWebSocket.open(tls, tls.inputStream, tls.outputStream, address.toString(), "/", MAX_MESSAGE_BYTES)
                    tls.soTimeout = SILENCE_LIMIT_MS
                    log("connected to the receiver")
                    return SignalingConnection(ws, fingerprint, log).start()
                } catch (e: IOException) {
                    try {
                        raw?.close()
                    } catch (_: IOException) {
                    }
                    log("receiver did not answer on one address: ${e.javaClass.simpleName}")
                    last = e.javaClass.simpleName
                }
            }
            throw IOException("could not reach the receiver on any address ($last)")
        }

        /**
         * TLS and the WebSocket upgrade over a pipe through a relay
         * (`SignalingClient::connect_over`): unpinned, so only for a
         * [ReceiverTarget.Reach], where the code bound to the certificate seen here
         * is the check. [stream] is aborted on any failure, and after
         * [silenceMs] with nothing from the receiver.
         */
        fun over(
            stream: FedStream,
            log: (String) -> Unit = {},
            handshakeMs: Long = HANDSHAKE_TIMEOUT_MS.toLong(),
            silenceMs: Long = SILENCE_LIMIT_MS.toLong(),
        ): SignalingConnection {
            val (context, seen) = SenderTls.unpinned()
            val raw = PipeSocket(stream)
            val timer = Timer("openplay-reach-handshake", true)
            try {
                timer.schedule(handshakeMs) { stream.abort() }
                // The name is for nobody: any certificate is taken and noted.
                val tls = context.socketFactory.createSocket(raw, PIPE_HOST, ReceiverTarget.DEFAULT_PORT, true) as SSLSocket
                tls.startHandshake()
                val fingerprint = seen.fingerprint ?: throw IOException("the receiver showed no certificate")
                val ws = ClientWebSocket.open(tls, tls.inputStream, tls.outputStream, PIPE_HOST, "/", MAX_MESSAGE_BYTES)
                log("connected to the receiver through the relay")
                return SignalingConnection(ws, fingerprint, log) {
                    if (raw.silentForMs() > silenceMs) stream.abort()
                }.start()
            } catch (e: Exception) {
                // Not only IOException: a TLS provider may not like a socket which is not one.
                stream.abort()
                throw IOException("could not reach the receiver through the relay (${e.javaClass.simpleName})")
            } finally {
                timer.cancel()
            }
        }

        private const val PIPE_HOST = "openplay.invalid"
    }
}

/** A pipe dressed as a connected [Socket], so that TLS can be laid over it, as core-net does for a fed stream. */
private class PipeSocket(private val stream: FedStream) : Socket() {
    @Volatile
    private var closed = false

    @Volatile
    private var lastRead = System.nanoTime()

    private val input = object : FilterInputStream(stream.inputStream) {
        override fun read(): Int = super.read().also { lastRead = System.nanoTime() }

        override fun read(b: ByteArray, off: Int, len: Int): Int = super.read(b, off, len).also { lastRead = System.nanoTime() }
    }

    fun silentForMs(): Long = (System.nanoTime() - lastRead) / 1_000_000

    override fun getInputStream(): InputStream = input

    override fun getOutputStream(): OutputStream = stream.outputStream

    override fun isConnected() = true

    override fun isBound() = true

    override fun isClosed() = closed

    override fun isInputShutdown() = closed

    override fun isOutputShutdown() = closed

    override fun getInetAddress(): InetAddress = InetAddress.getLoopbackAddress()

    override fun getPort() = ReceiverTarget.DEFAULT_PORT

    override fun setSoTimeout(timeout: Int) = Unit

    override fun getSoTimeout() = 0

    override fun setSoLinger(on: Boolean, linger: Int) = Unit

    override fun shutdownInput() = close()

    override fun shutdownOutput() = close()

    override fun close() {
        closed = true
        stream.abort()
    }
}
