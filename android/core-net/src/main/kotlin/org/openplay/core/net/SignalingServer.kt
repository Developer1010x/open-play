package org.openplay.core.net

import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.GateTransport
import org.openplay.core.protocol.ParseException
import org.openplay.core.protocol.SignalingCodec
import org.openplay.core.protocol.SignalingMessage
import org.openplay.core.protocol.ValidationException
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.BlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket

/**
 * The limits of `crates/net/openplay-signaling/src/server.rs`. The defaults are
 * the Rust values, and `SignalingLimitsTest` reads them out of the Rust sources so
 * the two cannot drift apart. Tests shorten the timers, as the Rust tests do with
 * `with_timers_for_test` and friends.
 */
data class SignalingLimits(
    /** `HANDSHAKE_TIMEOUT`: for TLS, again for the WebSocket upgrade, and for each write. */
    val handshakeTimeoutMs: Long = 10_000,
    /** `IDLE_TIMEOUT`: a connection with no frame at all (not even a pong) this long is closed. */
    val idleTimeoutMs: Long = 120_000,
    /** `KEEPALIVE_INTERVAL`: the server pings each connection this often. */
    val keepaliveIntervalMs: Long = 30_000,
    /** `MAX_CONNECTIONS`: more are closed at once, never queued. */
    val maxConnections: Int = 16,
    /** `MAX_CONNECTIONS_PER_IP`. */
    val maxConnectionsPerIp: Int = 3,
    /** `HELLO_DEADLINE`: a valid `session_request` must arrive this soon after the upgrade. */
    val helloDeadlineMs: Long = 15_000,
    /** `MAX_MESSAGES_PER_SECOND`, counted in fixed one-second windows over every message and control frame. */
    val maxMessagesPerSecond: Int = 50,
    /** `MAX_MESSAGE_BYTES` (lib.rs): the largest frame and the largest reassembled message. */
    val maxMessageBytes: Int = 64 * 1024,
    /** `CLOSE_TIMEOUT`: after we close, how long the peer has to close too. */
    val closeTimeoutMs: Long = 2_000,
    /** `ACCEPT_BACKOFF`: the pause after a failed `accept`. */
    val acceptBackoffMs: Long = 100,
    /** `LISTEN_BACKLOG`. */
    val listenBacklog: Int = 1024,
    /** The reply queue of one connection (`mpsc::channel(32)` in `serve_connection`). */
    val replyQueue: Int = 32,
    /**
     * `MAX_FED_CONNECTIONS`: how many connections may come through [SignalingServer.feed].
     * The per-address limit cannot hold those back (each has an address of its
     * own), so this keeps slots free for senders on the network.
     */
    val maxFedConnections: Int = 8,
)

/**
 * A connected byte stream the server did not accept itself: a pipe through a
 * Reach relay (`RelayPipe` in core-reach). The peer speaks first (TLS client).
 * A port of what Rust's `StreamFeed::offer` takes.
 */
interface FedStream {
    val inputStream: InputStream
    val outputStream: OutputStream

    /**
     * Ends the stream at once, waking any thread blocked on it. Must never wait
     * on anything (no lock a writer may hold, no goodbye that may block): the
     * server calls it from its timer thread, as it closes a TCP socket with an RST.
     */
    fun abort()
}

/** What the server hands to the one thread that runs the [org.openplay.core.protocol.Gate]. */
sealed interface ServerEvent {
    val connection: ConnectionId

    /**
     * A message that parsed and passed `validate()`. Nothing else is ever passed on.
     *
     * For a connection from [SignalingServer.feed], [peer] is an address of its
     * own in 100::/64 that no real peer has (two relayed senders never share
     * one); use it to tell connections apart, never to decide where one came
     * from: that is [viaFeed], which the gate gets as `viaRelay`.
     */
    data class Message(
        override val connection: ConnectionId,
        val peer: InetAddress,
        val message: SignalingMessage,
        val reply: ConnectionHandle,
        val viaFeed: Boolean,
    ) : ServerEvent

    /** A connection that had completed its upgrade has ended; give it to `Gate.connectionClosed`. */
    data class Closed(override val connection: ConnectionId) : ServerEvent
}

/**
 * Sends to one connected sender. [send] never blocks, as `ConnectionHandle::send`
 * in Rust: a peer that stops reading must not freeze the thread that runs the gate.
 */
class ConnectionHandle internal constructor(
    val id: ConnectionId,
    private val queue: BlockingQueue<SignalingMessage>,
    private val closeRequested: AtomicBoolean,
    private val alive: AtomicBoolean,
    private val wakeWriter: () -> Unit,
) {
    /** Queues [message]. False if the peer is gone or its queue is full; the message is dropped. */
    fun send(message: SignalingMessage): Boolean = alive.get() && !closeRequested.get() && queue.offer(message)

    /** Sends what is queued, then closes. Messages from the peer after this are not passed on. */
    fun close() {
        closeRequested.set(true)
        wakeWriter()
    }

    val isConnected: Boolean get() = alive.get()
}

/**
 * The receiver's TLS WebSocket signaling server, a port of `SignalingServer` in
 * `crates/net/openplay-signaling/src/server.rs`. It only carries messages:
 * Allow, the code and one guess per Allow stay in the
 * [org.openplay.core.protocol.Gate], which gets every message through [events].
 *
 * Plain blocking sockets: one thread accepts, and each connection has a reader
 * and a writer thread, so at most `2 * maxConnections + 2` threads. Where each
 * limit is enforced is listed in android/README.md.
 *
 * Every deadline is an alarm on one timer thread that closes the connection's
 * **raw TCP socket** with an RST. It never closes the `SSLSocket`: that takes the
 * TLS record lock to write `close_notify`, and a writer stuck on a peer that
 * stopped reading holds the lock, so the timer thread would block forever. Nor
 * is any deadline a socket timeout: the JDK reads one TLS record with many
 * socket reads, and the timeout restarts for each, so a peer trickling one
 * record could stretch it without limit.
 *
 * Connections it did not accept itself, such as a pipe through a Reach relay,
 * come in through [feed] (Rust's `StreamFeed`) and get the same TLS, limits and
 * timers. Each has an address of its own in 100::/64 (RFC 6666, discard only),
 * so one refused sender never puts the cool-down or the per-address limit on
 * another behind the same relay, and its events say [ServerEvent.Message.viaFeed].
 * A TCP peer in that block is refused, so no host on the network can pass for
 * a relayed one or share their counting.
 */
class SignalingServer private constructor(
    private val listener: ServerSocket,
    private val ssl: SSLContext,
    private val events: BlockingQueue<ServerEvent>,
    private val limits: SignalingLimits,
    private val log: (String) -> Unit,
    /** [SignalingCodec.read]; tests put in one that throws what no real input makes it throw. */
    private val decode: (String) -> SignalingMessage,
    /** Makes the connection threads; tests put in one that fails. */
    private val newThread: (String, Runnable) -> Thread,
) : Closeable {
    private val stopped = AtomicBoolean(false)
    private val connectionSlots = Semaphore(limits.maxConnections)
    private val fedSlots = Semaphore(limits.maxFedConnections)
    private val perIp = HashMap<InetAddress, Int>()
    private val nextId = AtomicLong(1)
    private val handles = ConcurrentHashMap<ConnectionId, ConnectionHandle>()

    /** The raw TCP socket of each live connection, and its threads, so [close] can end them. */
    private val sockets = ConcurrentHashMap<ConnectionId, Socket>()
    private val threads = ConcurrentHashMap.newKeySet<Thread>()
    // Cancelled alarms are dropped at once (every message and write sets one), not
    // kept until their delay ends.
    private val timers = ScheduledThreadPoolExecutor(1) { r -> Thread(r, "openplay-signaling-timers").apply { isDaemon = true } }
        .apply { removeOnCancelPolicy = true }

    /** The port actually bound; differs from the one asked for when that was 0. */
    val port: Int get() = listener.localPort

    /** The [GateTransport] the gate replies through. */
    val transport: GateTransport = object : GateTransport {
        override fun send(connection: ConnectionId, message: SignalingMessage) {
            handles[connection]?.send(message)
        }

        override fun close(connection: ConnectionId) {
            handles[connection]?.close()
        }
    }

    companion object {
        /** TLS 1.3 suites, and for 1.2 only ECDHE-ECDSA with AES-GCM or ChaCha20: what rustls offers, no CBC. */
        internal val CIPHER_SUITES = listOf(
            "TLS_AES_128_GCM_SHA256",
            "TLS_AES_256_GCM_SHA384",
            "TLS_CHACHA20_POLY1305_SHA256",
            "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
            "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
            "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
        )

        /**
         * Binds now, so a port clash is known before the receiver says it is ready
         * and before mDNS registers the port. [address] null is the wildcard,
         * which is dual-stack on Linux and Android.
         *
         * [events] must be bounded (an `ArrayBlockingQueue`, or a
         * `LinkedBlockingQueue` with a capacity): a full queue holds the
         * connection's reader back, as the bounded channel does in Rust. An
         * unbounded queue is refused with [IllegalArgumentException].
         */
        fun bind(
            ssl: SSLContext,
            port: Int,
            events: BlockingQueue<ServerEvent>,
            address: InetAddress? = null,
            limits: SignalingLimits = SignalingLimits(),
            log: (String) -> Unit = {},
        ): SignalingServer = bind(ssl, port, events, address, limits, log, SignalingCodec::read) { name, r -> Thread(r, name) }

        internal fun bind(
            ssl: SSLContext,
            port: Int,
            events: BlockingQueue<ServerEvent>,
            address: InetAddress?,
            limits: SignalingLimits,
            log: (String) -> Unit,
            decode: (String) -> SignalingMessage,
            newThread: (String, Runnable) -> Thread,
        ): SignalingServer {
            require(events.remainingCapacity().toLong() + events.size < Int.MAX_VALUE) { "the event queue must be bounded, for backpressure" }
            val listener = ServerSocket()
            try {
                listener.reuseAddress = true
                listener.bind(InetSocketAddress(address, port), limits.listenBacklog)
            } catch (e: IOException) {
                listener.close()
                throw e
            }
            return SignalingServer(listener, ssl, events, limits, log, decode, newThread)
        }
    }

    /** Starts accepting on a daemon thread. */
    fun start(): SignalingServer {
        Thread(::acceptLoop, "openplay-signaling-accept").apply { isDaemon = true }.start()
        return this
    }

    /** The handle of a connection that is open now, or null. */
    fun handle(connection: ConnectionId): ConnectionHandle? = handles[connection]

    /**
     * Serves [stream] as one more connection (Rust's `StreamFeed::offer`).
     * False if the server has stopped (the stream is then aborted). True means
     * handed over, not served: like a TCP connection, it is closed without a
     * word when the server is at its limits. Never blocks.
     */
    fun feed(stream: FedStream): Boolean {
        if (stopped.get()) {
            abortQuietly(stream)
            return false
        }
        val id = nextId.getAndIncrement()
        val ip = fedAddress(id)
        val raw = FedSocket(stream, ip)
        if (!connectionSlots.tryAcquire()) {
            log("Connection limit reached, refusing a relayed connection")
            kill(raw)
            return true
        }
        if (!fedSlots.tryAcquire()) {
            connectionSlots.release()
            log("Too many relayed connections, refusing")
            kill(raw)
            return true
        }
        serve(raw, ip, id, viaFeed = true) { fedSlots.release() }
        return true
    }

    /** Stops accepting and drops every connection, including readers waiting on a full [events] queue. */
    override fun close() {
        if (!stopped.compareAndSet(false, true)) return
        try {
            listener.close()
        } catch (_: IOException) {
        }
        sockets.values.forEach(::kill)
        threads.forEach(Thread::interrupt)
        timers.shutdownNow()
    }

    private fun acceptLoop() {
        while (!stopped.get()) {
            val raw = try {
                listener.accept()
            } catch (e: IOException) {
                if (stopped.get()) return
                log("Failed to accept a connection: ${e.message}")
                Thread.sleep(limits.acceptBackoffMs)
                continue
            }
            val ip = raw.inetAddress
            if (inFedBlock(ip)) {
                log("A connection from the address block of relayed ones, refusing")
                kill(raw)
                continue
            }
            // Refuse, never queue: a backlog of half-open connections is the
            // cheapest denial of service against a receiver.
            if (!connectionSlots.tryAcquire()) {
                log("Connection limit reached, refusing $ip")
                kill(raw)
                continue
            }
            serve(raw, ip, nextId.getAndIncrement(), viaFeed = false) {}
        }
    }

    /**
     * Takes [ip]'s slot and starts the connection's thread. The caller holds a
     * connection slot; this gives it back (and runs [releaseMore]) on every path.
     */
    private fun serve(raw: Socket, ip: InetAddress, id: ConnectionId, viaFeed: Boolean, releaseMore: () -> Unit) {
        if (!takeIpSlot(ip)) {
            connectionSlots.release()
            releaseMore()
            log("Too many connections from $ip, refusing")
            kill(raw)
            return
        }
        sockets[id] = raw
        val release = {
            sockets.remove(id)
            giveIpSlot(ip)
            connectionSlots.release()
            releaseMore()
        }
        try {
            val thread = newThread(
                "openplay-signaling-$id",
                Runnable {
                    threads += Thread.currentThread()
                    try {
                        if (!stopped.get()) Connection(raw, id, ip, viaFeed).run()
                    } catch (e: Exception) {
                        // Never let an exception out of a thread: on Android that ends the app.
                        log("Connection with $ip ended by an error: $e")
                    } finally {
                        threads -= Thread.currentThread()
                        end(raw)
                        release()
                    }
                },
            )
            thread.isDaemon = true
            thread.start()
        } catch (t: Throwable) {
            // No thread (out of memory or threads): give everything back, keep accepting.
            log("Could not start a thread for $ip: $t")
            kill(raw)
            release()
        }
    }

    private fun takeIpSlot(ip: InetAddress): Boolean = synchronized(perIp) {
        val count = perIp[ip] ?: 0
        if (count >= limits.maxConnectionsPerIp) return false
        perIp[ip] = count + 1
        true
    }

    private fun giveIpSlot(ip: InetAddress) {
        synchronized(perIp) {
            val count = (perIp[ip] ?: return) - 1
            // Empty entries go, so the table is only as large as the live set.
            if (count <= 0) perIp.remove(ip) else perIp[ip] = count
        }
    }

    /** In [ms], unless cancelled, [kill]s [raw] and runs [then]. Null once the server has stopped. */
    private fun alarm(raw: Socket, ms: Long, then: () -> Unit = {}): ScheduledFuture<*>? =
        try {
            timers.schedule({
                then()
                kill(raw)
            }, ms.coerceAtLeast(0), TimeUnit.MILLISECONDS)
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            kill(raw) // stopped: the connection goes too
            null
        }

    /** Runs [action]; if it is not done in [ms], the raw socket is killed, which ends it with an exception. */
    private fun <T> within(raw: Socket, ms: Long, action: () -> T): T {
        val alarm = alarm(raw, ms)
        try {
            return action()
        } finally {
            alarm?.cancel(false)
        }
    }

    /** Hands [event] to the gate's queue, waiting while it is full, until the server stops. */
    private fun deliver(event: ServerEvent): Boolean {
        try {
            while (!stopped.get()) {
                if (events.offer(event, 100, TimeUnit.MILLISECONDS)) return true
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
        return false
    }

    private inner class Connection(
        private val raw: Socket,
        private val id: ConnectionId,
        private val peer: InetAddress,
        private val viaFeed: Boolean,
    ) {
        private val replies = LinkedBlockingQueue<SignalingMessage>(limits.replyQueue)
        private val closeRequested = AtomicBoolean(false)
        private val alive = AtomicBoolean(false)
        private val writeLock = Any()
        private lateinit var output: OutputStream
        private var writer: Thread? = null

        fun run() {
            val socket: SSLSocket
            val input: BufferedInputStream
            try {
                // `HANDSHAKE_TIMEOUT` twice, as in `serve_connection`: TLS, then the upgrade.
                socket = within(raw, limits.handshakeTimeoutMs) {
                    (ssl.socketFactory.createSocket(raw, null, raw.port, false) as SSLSocket).apply {
                        useClientMode = false
                        needClientAuth = false
                        enabledProtocols = supportedProtocols.filter { it == "TLSv1.3" || it == "TLSv1.2" }.toTypedArray()
                        enabledCipherSuites = CIPHER_SUITES.filter { it in supportedCipherSuites }.toTypedArray()
                        startHandshake()
                    }
                }
                input = BufferedInputStream(socket.inputStream)
                output = BufferedOutputStream(socket.outputStream)
                val upgraded = within(raw, limits.handshakeTimeoutMs) { WebSocket.acceptUpgrade(input, output) }
                if (!upgraded) {
                    log("WebSocket upgrade refused for $peer")
                    return
                }
            } catch (e: IOException) {
                log("TLS or WebSocket handshake failed or timed out for $peer: ${e.message}")
                return
            }

            alive.set(true)
            val handle = ConnectionHandle(id, replies, closeRequested, alive) { writer?.interrupt() }
            handles[id] = handle
            try {
                val writerThread = newThread(
                    "openplay-signaling-$id-write",
                    Runnable {
                        threads += Thread.currentThread()
                        try {
                            writeLoop()
                        } catch (e: Exception) {
                            log("Writer for $peer ended by an error: $e")
                            kill(raw)
                        } finally {
                            threads -= Thread.currentThread()
                        }
                    },
                ).apply { isDaemon = true }
                writer = writerThread
                writerThread.start()
            } catch (t: Throwable) {
                log("Could not start a writer for $peer: $t")
                alive.set(false)
                handles.remove(id)
                return
            }
            try {
                readLoop(input, handle)
            } finally {
                alive.set(false)
                handles.remove(id)
                writer?.interrupt()
                end(raw)
                deliver(ServerEvent.Closed(id))
            }
        }

        private fun readLoop(input: BufferedInputStream, handle: ConnectionHandle) {
            val reader = WebSocket.Reader(input, limits.maxMessageBytes)
            val helloBy = System.nanoTime() + limits.helloDeadlineMs * 1_000_000
            var saidHello = false
            var windowStart = System.nanoTime()
            var inWindow = 0
            while (true) {
                // Each wait for the next message ends at the idle timeout, or at
                // the hello deadline while no `session_request` has come. The
                // alarm kills the raw socket, however slowly bytes trickle in.
                val now = System.nanoTime()
                val idleBy = now + limits.idleTimeoutMs * 1_000_000
                val deadline = if (saidHello) idleBy else minOf(idleBy, helloBy)
                val hello = !saidHello && deadline == helloBy
                val expired = AtomicBoolean(false)
                val alarm = alarm(raw, (deadline - now) / 1_000_000) { expired.set(true) }
                val message = try {
                    reader.next() ?: return
                } catch (e: WebSocket.ProtocolException) {
                    log("WebSocket error from $peer: ${e.message}")
                    sendControl(WebSocket.OP_CLOSE, WebSocket.closePayload(e.code))
                    return
                } catch (e: IOException) {
                    if (expired.get()) log(if (hello) "No session request in time from $peer, closing" else "Connection idle, closing $peer")
                    return
                } finally {
                    alarm?.cancel(false)
                }

                if (System.nanoTime() - windowStart >= 1_000_000_000L) {
                    windowStart = System.nanoTime()
                    inWindow = 0
                }
                if (++inWindow > limits.maxMessagesPerSecond) {
                    log("Too many messages from $peer, closing")
                    return
                }

                when (message.opcode) {
                    WebSocket.OP_PING -> sendControl(WebSocket.OP_PONG, message.payload)
                    WebSocket.OP_CLOSE -> {
                        if (!closeRequested.get()) sendControl(WebSocket.OP_CLOSE, WebSocket.closePayload(WebSocket.CLOSE_NORMAL))
                        return
                    }
                    WebSocket.OP_TEXT -> {
                        // After our close, the last replies may still be going out,
                        // but nothing the peer says is passed on.
                        if (closeRequested.get()) continue
                        val text = try {
                            message.text()
                        } catch (e: WebSocket.ProtocolException) {
                            sendControl(WebSocket.OP_CLOSE, WebSocket.closePayload(e.code))
                            return
                        }
                        // Parse and `validate()` before any state sees it. A bad
                        // message is dropped with no reply, as in Rust.
                        val parsed = try {
                            decode(text)
                        } catch (e: ParseException) {
                            log("Invalid message from $peer")
                            continue
                        } catch (e: ValidationException) {
                            log("Rejecting message from $peer: ${e.message}")
                            continue
                        } catch (e: RuntimeException) {
                            // Not expected from the codec, but a message must never end the thread.
                            log("Invalid message from $peer: ${e.javaClass.simpleName}")
                            continue
                        }
                        if (parsed is SignalingMessage.SessionRequest) saidHello = true
                        if (!deliver(ServerEvent.Message(id, peer, parsed, handle, viaFeed))) return
                    }
                    else -> {} // binary and pong are ignored
                }
            }
        }

        private fun writeLoop() {
            var nextPing = System.nanoTime() + limits.keepaliveIntervalMs * 1_000_000
            while (alive.get()) {
                if (closeRequested.get()) {
                    // Send what is queued (the last session_end or session_reject), then close.
                    while (true) writeText(replies.poll() ?: break)
                    sendControl(WebSocket.OP_CLOSE, WebSocket.closePayload(WebSocket.CLOSE_NORMAL))
                    // The peer has `closeTimeoutMs` to close too, then the socket goes with a
                    // FIN, as in Rust, so bytes still unsent (that last reply) are delivered.
                    // Nothing writes any more, so a plain close cannot block.
                    try {
                        timers.schedule({ end(raw) }, limits.closeTimeoutMs, TimeUnit.MILLISECONDS)
                    } catch (_: java.util.concurrent.RejectedExecutionException) {
                        end(raw)
                    }
                    return
                }
                val wait = nextPing - System.nanoTime()
                if (wait <= 0) {
                    if (!sendControl(WebSocket.OP_PING, ByteArray(0))) return
                    nextPing = System.nanoTime() + limits.keepaliveIntervalMs * 1_000_000
                    continue
                }
                val message = try {
                    replies.poll(wait, TimeUnit.NANOSECONDS)
                } catch (_: InterruptedException) {
                    continue // close() wakes us; the loop looks at the flags
                } ?: continue
                if (!writeText(message)) return
            }
        }

        private fun writeText(message: SignalingMessage): Boolean =
            write(WebSocket.OP_TEXT, SignalingCodec.encode(message).toByteArray(Charsets.UTF_8))

        private fun sendControl(opcode: Int, payload: ByteArray): Boolean = write(opcode, payload)

        /** One frame; a peer that has stopped reading gets `handshakeTimeoutMs`, then the raw socket is killed. */
        private fun write(opcode: Int, payload: ByteArray): Boolean = synchronized(writeLock) {
            try {
                within(raw, limits.handshakeTimeoutMs) { WebSocket.writeFrame(output, opcode, payload) }
                true
            } catch (e: IOException) {
                log("Failed to send to $peer: ${e.message}")
                kill(raw)
                false
            }
        }
    }
}

/**
 * Closes a raw TCP socket with a FIN, so what we sent last (a `400`, a close
 * frame, a final reply) still arrives. Used when a connection ends normally;
 * deadlines and [SignalingServer.close] use [kill]. Does not block: lingering is
 * off by default, and the `SSLSocket` and its lock are never touched.
 */
private fun end(raw: Socket) {
    try {
        raw.close()
    } catch (_: IOException) {
    }
}

/**
 * Ends a raw TCP socket at once: linger 0 makes `close` send an RST and return,
 * and wakes any thread blocked on it. Never blocks, so it is safe on the timer
 * thread. (Closing the `SSLSocket` instead can block; see [SignalingServer].)
 */
private fun kill(raw: Socket) {
    try {
        raw.setSoLinger(true, 0)
    } catch (_: IOException) {
    }
    try {
        raw.close()
    } catch (_: IOException) {
    }
}

/**
 * The address shown for connection [id] from [SignalingServer.feed] (Rust's
 * `fed_peer`): 100::/64 with the id in the low bits. All pipes of a relay come
 * from the relay's address; giving each its own keeps one refused sender's
 * cool-down and per-address limit off every other sender behind the relay.
 */
internal fun fedAddress(id: ConnectionId): InetAddress {
    val bytes = ByteArray(16)
    bytes[0] = 0x01
    for (i in 0 until 8) bytes[15 - i] = (id ushr (8 * i)).toByte()
    return InetAddress.getByAddress(bytes)
}

/** Whether [ip] is in the block of [fedAddress] (Rust's `in_fed_block`). */
internal fun inFedBlock(ip: InetAddress): Boolean {
    if (ip !is Inet6Address) return false
    val b = ip.address
    return b[0] == 0x01.toByte() && (1 until 8).all { b[it] == 0.toByte() }
}

private fun abortQuietly(stream: FedStream) {
    try {
        stream.abort()
    } catch (_: Exception) {
    }
}

/**
 * A [FedStream] dressed as a connected [Socket], so the server's TLS layering
 * (`createSocket(raw, ...)`), deadlines and clean-up treat it as a TCP
 * connection. Closing it, gently ([end]) or not ([kill]), aborts the stream:
 * that never blocks, and what was written before still goes out first.
 */
private class FedSocket(private val stream: FedStream, private val address: InetAddress) : Socket() {
    @Volatile
    private var closed = false

    override fun getInputStream(): InputStream = stream.inputStream

    override fun getOutputStream(): OutputStream = stream.outputStream

    override fun isConnected() = true

    override fun isBound() = true

    override fun isClosed() = closed

    override fun isInputShutdown() = closed

    override fun isOutputShutdown() = closed

    override fun getInetAddress(): InetAddress = address

    override fun getPort() = 0

    override fun setSoLinger(on: Boolean, linger: Int) = Unit

    override fun setSoTimeout(timeout: Int) = Unit

    override fun getSoTimeout() = 0

    override fun shutdownInput() = close()

    override fun shutdownOutput() = close()

    override fun close() {
        if (closed) return
        closed = true
        abortQuietly(stream)
    }
}
