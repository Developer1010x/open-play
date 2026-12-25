package org.openplay.core.sender

import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.ValidationException
import org.openplay.core.protocol.SignalingMessage
import java.io.Closeable
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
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
            if (target.addresses.isEmpty()) throw IOException("the receiver has no reachable address")
            var last: String? = null
            for (address in target.addresses) {
                val (context, seen) = when (target) {
                    is ReceiverTarget.Discovered -> SenderTls.pinned(target.fingerprint)
                    is ReceiverTarget.Manual -> SenderTls.unpinned()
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
    }
}
