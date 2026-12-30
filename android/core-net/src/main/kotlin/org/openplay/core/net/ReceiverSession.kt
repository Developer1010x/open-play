package org.openplay.core.net

import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.Gate
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.PromptId
import org.openplay.core.protocol.SignalingMessage
import java.io.Closeable
import java.util.concurrent.BlockingQueue
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Joins the [SignalingServer] to the [Gate]: the receiver's session loop, the
 * gate half of `crates/apps/openplay-receiver/src/net/session.rs`.
 *
 * The gate wants one owning thread, so this class has one (the "gate thread").
 * A pump thread takes each [ServerEvent] from the server's queue and runs it
 * there, waiting for it to finish before taking the next: the server's bounded
 * queue keeps its backpressure. The person's taps ([decide], [endSession]) are
 * posted to the same thread, so they are ordered with the messages.
 *
 * Nothing here answers for the person: a sender is let in only by [decide] with
 * Allow followed by a passing proof, which the [Gate] checks. There is no timer
 * that answers a prompt.
 *
 * What the screen shows is [status] (any thread) and [onChange] (called on the
 * gate thread after a step changed the status or the senders on screen). The
 * code is in [GateStatus.ShowingCode.code]; this class never logs a status or a
 * message, and its log lines carry only exception class names and Rust error
 * codes, never a code or a secret.
 *
 * **One server, one gate, one session.** Connection ids restart with each
 * [SignalingServer], so this class owns [server] and [gate] for their whole
 * life: [close] stops the server, then closes the gate (every prompt and code
 * leaves the screen and its handle is freed, every session is forgotten). Build
 * a new server, gate and session to start again.
 *
 * Messages that are not the gate's own (SDP, ICE, bitrate hints) from a
 * connection already let in go to [onSessionMessage], for the media layer, on
 * the gate thread. From anyone else they are dropped, as in Rust. A `ping` from
 * a sender let in is answered here with a `pong` carrying this device's own
 * clock (never an echo of the sender's, as `session.rs` notes), so the media
 * layer never sees one.
 *
 * [onSessionEnded] is called on the gate thread once for each sender that
 * leaves the screen, by any route: its `session_end`, the person's End, its
 * connection closing, or [close]. The media layer frees that sender's media
 * there.
 */
class ReceiverSession(
    private val server: SignalingServer,
    private val events: BlockingQueue<ServerEvent>,
    private val gate: Gate,
    private val onChange: (GateStatus, List<Admitted>) -> Unit = { _, _ -> },
    private val onSessionMessage: (ConnectionId, SignalingMessage) -> Unit = { _, _ -> },
    private val onSessionEnded: (ConnectionId) -> Unit = {},
    private val clock: () -> Long = System::currentTimeMillis,
    private val log: (String) -> Unit = {},
) : Closeable {
    private val stopped = AtomicBoolean(false)
    private val gateThread = Executors.newSingleThreadExecutor { r -> Thread(r, GATE_THREAD).apply { isDaemon = true } }
    private val pump = Thread(::pumpLoop, "openplay-gate-events").apply { isDaemon = true }

    /** The senders on screen, as of the last step. Any thread. */
    @Volatile
    var admitted: List<Admitted> = emptyList()
        private set

    /** What the screen shows. Any thread. */
    val status: GateStatus get() = gate.status

    /** Starts the pump thread and returns this session. */
    fun start(): ReceiverSession {
        pump.start()
        return this
    }

    /**
     * The person's answer to the prompt or code named by [prompt]: Allow or Deny
     * on a prompt, Deny on a code. Runs on the gate thread; a stale [prompt] is
     * ignored by the gate.
     */
    fun decide(connection: ConnectionId, prompt: PromptId, accept: Boolean, remember: Boolean) =
        post { gate.decide(connection, prompt, accept, remember) }

    /**
     * Reach on or off (`Gate.setReach`): while it is off, nothing from the relay
     * gets a prompt. Off also ends every relayed connection that is not a sender
     * on screen; a relayed cast carries on.
     */
    fun setReach(on: Boolean) = post {
        gate.setReach(on)
        if (!on) server.closeFed(keep = gate::isAdmitted)
    }

    /** The person takes one sender off the screen. */
    fun endSession(connection: ConnectionId) = post { gate.endSession(connection) }

    /** Stops the server and the loop, and clears the gate. */
    override fun close() {
        if (!stopped.compareAndSet(false, true)) return
        server.close()
        pump.interrupt()
        if (Thread.currentThread().name == GATE_THREAD) {
            closeGate()
        } else {
            try {
                gateThread.submit(::closeGate).get(CLOSE_WAIT_SECONDS, TimeUnit.SECONDS)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            } catch (e: Exception) {
                log("gate close failed: ${e.javaClass.simpleName}")
            }
        }
        gateThread.shutdownNow()
    }

    private fun closeGate() {
        val before = admitted
        gate.close()
        admitted = emptyList()
        tellEnded(before)
        try {
            onChange(gate.status, admitted)
        } catch (e: Exception) {
            log("status listener failed: ${e.javaClass.simpleName}")
        }
    }

    /** [onSessionEnded] for every sender in [before] that is no longer on screen. */
    private fun tellEnded(before: List<Admitted>) {
        val now = admitted.map { it.connection }.toSet()
        for (gone in before.map { it.connection }.filter { it !in now }) {
            try {
                onSessionEnded(gone)
            } catch (e: Exception) {
                log("session end listener failed: ${e.javaClass.simpleName}")
            }
        }
    }

    private fun pumpLoop() {
        while (!stopped.get()) {
            val event = try {
                events.take()
            } catch (_: InterruptedException) {
                return
            }
            val step = try {
                gateThread.submit { handle(event) }
            } catch (_: RejectedExecutionException) {
                return
            }
            try {
                step.get()
            } catch (_: InterruptedException) {
                return
            } catch (_: ExecutionException) {
                // Reported by `step` itself.
            }
        }
    }

    private fun handle(event: ServerEvent) = step {
        when (event) {
            is ServerEvent.Closed -> gate.connectionClosed(event.connection)
            is ServerEvent.Message -> when (event.message) {
                is SignalingMessage.SessionRequest,
                is SignalingMessage.PairingResponse,
                is SignalingMessage.AuthResponse,
                is SignalingMessage.SessionEnd,
                is SignalingMessage.Ability,
                -> gate.onMessage(event.connection, event.peer, event.message, viaRelay = event.viaFeed)
                is SignalingMessage.Ping -> if (gate.isAdmitted(event.connection)) {
                    server.transport.send(
                        event.connection,
                        SignalingMessage.Pong(event.message.timestampMs, clock().coerceAtLeast(0).toULong()),
                    )
                }
                else -> if (gate.isAdmitted(event.connection)) onSessionMessage(event.connection, event.message)
            }
        }
    }

    private fun post(action: () -> Unit) {
        try {
            gateThread.execute { step(action) }
        } catch (_: RejectedExecutionException) {
            // Closed: the tap has nothing left to answer.
        }
    }

    /** Runs one step on the gate thread and tells [onChange] if the screen changed. */
    private fun step(action: () -> Unit) {
        val before = gate.status
        val beforeAdmitted = admitted
        try {
            action()
        } catch (e: Exception) {
            // The gate has already refused whatever this was; only the class name, never the content.
            log("gate step failed: ${e.javaClass.simpleName}")
        } catch (e: Error) {
            log("gate stopped: ${e.javaClass.simpleName}")
            close()
            throw e
        } finally {
            admitted = gate.admitted
            // After close() (an Error above) closeGate has told them already.
            if (!stopped.get()) tellEnded(beforeAdmitted)
            if (gate.status != before || admitted != beforeAdmitted) {
                try {
                    onChange(gate.status, admitted)
                } catch (e: Exception) {
                    log("status listener failed: ${e.javaClass.simpleName}")
                }
            }
        }
    }

    companion object {
        private const val GATE_THREAD = "openplay-gate"
        private const val CLOSE_WAIT_SECONDS = 5L

        /**
         * The gate's `onFailure` for a [Gate] run by this class: it logs the
         * exception's class and, for an error from the JNI library, its error
         * name (`Rust error: openplay pairing error 3 SPENT`). Never another
         * message, which might one day carry something it should not.
         */
        fun failureLog(log: (String) -> Unit): (Throwable) -> Unit = { t ->
            val rust = t.message?.takeIf { it.startsWith("Rust error: openplay pairing error ") }
                ?.split(" ")?.take(7)?.joinToString(" ")
            log("gate: ${t.javaClass.simpleName}${rust?.let { " ($it)" }.orEmpty()}")
        }
    }
}
