package org.openplay.core.protocol

import java.net.InetAddress

/** One signaling connection, as the server numbers them. */
typealias ConnectionId = Long

/**
 * Names one question on screen: a cast prompt, or the code shown after Allow.
 * Each one gets a new id that the gate never hands out again, so an answer
 * meant for one question can never answer another. (#182 names each question,
 * window/question.rs.)
 *
 * Connection ids are unique only within one signaling server: the Kotlin
 * server, like Rust's (`openplay-signaling` server.rs:311), counts from 1. So
 * one [Gate] serves one server, and [Gate.close] when that server stops; a
 * closed gate ignores everything, so a new server's connection 1 can never
 * inherit an old prompt, code or session.
 */
@JvmInline
value class PromptId(val value: Long)

/** Where the gate's replies go. The signaling server implements it. */
interface GateTransport {
    /** Sends one message to this connection. */
    fun send(connection: ConnectionId, message: SignalingMessage)

    /** Closes the connection after what was sent. */
    fun close(connection: ConnectionId)
}

/** What the receiver's screen shows (`Status` in the Rust receiver's `net/mod.rs`). */
sealed interface GateStatus {
    /** No prompt and no code is on screen. */
    data object Waiting : GateStatus

    /**
     * A sender asks to cast. Answer with [Gate.decide] and this [prompt].
     * [viaRelay]: it came through a Reach relay, so show [ReachText.PROMPT] and
     * no "remember" box (window/prompt.rs).
     */
    data class PendingConsent(
        val senderName: String,
        val connection: ConnectionId,
        val prompt: PromptId,
        val viaRelay: Boolean,
    ) : GateStatus

    /**
     * Allow was pressed and the code is typed at the sender. Deny with this [prompt] cancels it.
     * [viaRelay]: show [ReachText.CODE] with it.
     */
    data class ShowingCode(
        val senderName: String,
        val code: String,
        val connection: ConnectionId,
        val prompt: PromptId,
        val viaRelay: Boolean,
    ) : GateStatus {
        /** Never the code: a status written to a log or an exception must not give it away. */
        override fun toString() =
            "ShowingCode(senderName=$senderName, code=******, connection=$connection, prompt=$prompt, viaRelay=$viaRelay)"
    }
}

/**
 * What the screen says about a sender that came through a Reach relay: the
 * Rust receiver's `VIA_RELAY` and `CODE_VIA_RELAY` (window/prompt.rs), word for
 * word. `ReachGateFixturesTest` reads them out of the Rust source.
 */
object ReachText {
    /** On the Allow prompt, in place of the "remember this device" box. */
    const val PROMPT =
        "This request came over the internet, through a relay. It is NOT from this network. " +
            "Allow it only if you gave someone the Reach ID."

    /** With the code. */
    const val CODE = "This device is on the internet and came through a relay."
}

/**
 * The receiver's settings the gate needs. `maxScreens` is 1 on a phone
 * (docs/android-receiver-design.md, section 5, step 5; decision 6); the Rust
 * receiver's default is 4 and its limit 5.
 */
data class GateConfig(
    /** Sent as `receiver_id` in `session_accept`. */
    val receiverName: String,
    val framerate: UInt = 30u,
    val maxBitrateKbps: UInt = 6000u,
    val maxScreens: Int = 1,
    /** The media layer can carry data channels. False until it can. */
    val dataChannels: Boolean = false,
) {
    init {
        require(maxScreens in 1..5) { "maxScreens must be between 1 and 5" }
    }
}

/** A sender let through both gates. */
data class Admitted(
    val connection: ConnectionId,
    val displayName: String,
    val framerate: UInt,
    val audio: Boolean,
    /** It came through a Reach relay (Rust's `Active::via_relay`): show it as such, and count it for Reach. */
    val viaRelay: Boolean,
)

/**
 * The two gates in front of the screen: Allow, then the code (or the proof of a
 * remembered sender). A port of `crates/apps/openplay-receiver/src/net/gate.rs`
 * and the gate parts of `session.rs` (`SessionEnd`, abilities, dead connections).
 *
 * - Nothing is accepted without a passing proof, and nothing times out into a yes.
 * - Remembered senders skip the code, never Allow.
 * - One guess per Allow: the first `pairing_response` or `auth_response` spends it.
 * - A prompt or code on screen is exclusive: another sender gets `busy`.
 * - A refused source waits (10 s, doubling to 120 s) before it can ask again.
 * - A sender that came through a Reach relay (`viaRelay`) needs Allow and the
 *   code every time: nothing remembered is used and nothing is remembered,
 *   whatever it or the screen says. Its refusal starts no cool-down (its address
 *   is its own and never comes back; the wait before the next Reach ID does
 *   that job, `ReachBackoff` in core-reach). While Reach is off ([setReach])
 *   a relayed request is refused, and one already on screen is taken away.
 * - Any failure after Allow (an engine or transport throw, an `Error`) ends in a
 *   refusal: the connection is closed, the cool-down starts, the handle is
 *   freed, and the prompt or code leaves the screen. It never ends in a yes.
 *
 * **Threading.** One thread owns the gate, as one task owns the Rust session
 * loop: [onMessage], [decide], [connectionClosed], [endSession] and [close] must all be
 * called on it; the UI posts its taps there. [status] alone may be read from any
 * thread (it is `@Volatile`); the UI draws from it and answers with the
 * [PromptId] it drew.
 *
 * Messages other than the gate's own (SDP, ICE, ping) are not handled here; the
 * media layer takes them only for a connection where [isAdmitted] is true.
 */
class Gate(
    private val config: GateConfig,
    private val engine: PairingEngine,
    private val remembered: RememberedSenders,
    /** The fingerprint of the certificate the signaling server presents. */
    private val fingerprint: String,
    private val transport: GateTransport,
    /** A monotonic clock in milliseconds, for the cool-down only. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Told about every failure the gate handled by refusing or carrying on, for the log. */
    private val onFailure: (Throwable) -> Unit = {},
    /** This device's screen, read as a sender is let in; told to that sender only. */
    private val screen: () -> Resolution? = { null },
    /**
     * Where an ability message from an admitted sender goes (the app's Quick
     * Send, Shared Clipboard and Pick Up), on the gate thread. Never called for
     * a connection that is not admitted: a stranger learns nothing. Null: this
     * build has no abilities, and a request is answered `unsupported`.
     */
    private val onAbility: ((ConnectionId, AbilityMessage) -> Unit)? = null,
) {
    private sealed interface Stage {
        data object Consent : Stage

        class Code(val handle: Long) : Stage

        class Remembered(val handle: Long) : Stage
    }

    private class Pending(
        val peer: InetAddress,
        val viaRelay: Boolean,
        val displayName: String,
        val framerate: UInt,
        val audio: Boolean,
        val senderId: String,
        val paired: Boolean,
        var prompt: PromptId,
        var remember: Boolean = false,
        var stage: Stage = Stage.Consent,
    )

    private class Cooldown(val until: Long, val delay: Long, val last: Long)

    private val pending = LinkedHashMap<ConnectionId, Pending>()

    /** Connections that have had their one prompt (gate.rs `prompted`). Forgotten when they close. */
    private val prompted = HashSet<ConnectionId>()
    private var closed = false
    private val active = mutableListOf<Admitted>()
    private val cooldowns = HashMap<InetAddress, Cooldown>()
    private val fingerprintBytes = fingerprint.toByteArray(Charsets.US_ASCII)
    private var lastPrompt = 0L

    /** Reach is on (gate.rs `self.reach.is_on()`). Off at every start, as in Rust. */
    private var reachOn = false

    @Volatile
    var status: GateStatus = GateStatus.Waiting
        private set

    /** Senders on screen, in joining order. */
    val admitted: List<Admitted> get() = active.toList()

    /** Whether this connection belongs to a sender on screen. */
    fun isAdmitted(connection: ConnectionId): Boolean = active.any { it.connection == connection }

    /**
     * Handles one message from the network. It is validated here again, so a
     * caller that forgot cannot get a broken message past the gate; one that
     * fails is dropped with no reply, as in Rust.
     *
     * [viaRelay] is the server's `viaFeed`: the connection came through a Reach
     * relay. Required, with no default, as in Rust: leaving it out would fail
     * open (a relayed sender treated as one from this network).
     */
    fun onMessage(connection: ConnectionId, peer: InetAddress, message: SignalingMessage, viaRelay: Boolean) {
        if (closed) return
        try {
            message.validate()
        } catch (_: ValidationException) {
            return
        }
        when (message) {
            is SignalingMessage.SessionRequest -> handleSessionRequest(connection, peer, viaRelay, message)
            is SignalingMessage.PairingResponse ->
                handleCodeAnswer(connection, message.senderPubEcdh, message.pinProof)
            is SignalingMessage.AuthResponse -> handleRememberedAnswer(connection, message.nonce, message.proof)
            is SignalingMessage.SessionEnd -> {
                // Only the owner can end its session; anyone else is ignored.
                if (isAdmitted(connection)) tearDown(connection, SessionEndReason.USER_STOPPED)
                // A sender that gives up while asking takes its prompt or code with it,
                // and its connection is closed (session.rs): it cannot ask again on it.
                pending.remove(connection)?.let {
                    freeStage(it)
                    closeQuietly(connection)
                    resetStatus()
                }
            }
            is SignalingMessage.Ability -> {
                // An ability needs a session first; a stranger learns nothing.
                // With no handler this build has no abilities: a request is `unsupported`.
                if (!isAdmitted(connection)) return
                val handler = onAbility
                if (handler != null) {
                    handler(connection, message.ability)
                } else {
                    message.ability.unsupportedReply()?.let { deliver(connection, it) }
                }
            }
            else -> Unit
        }
    }

    /**
     * The person's answer to the question named by [prompt]: Allow or Deny on
     * [GateStatus.PendingConsent], or Deny on [GateStatus.ShowingCode] to cancel
     * the code. An answer whose prompt is no longer on screen is ignored.
     */
    fun decide(connection: ConnectionId, prompt: PromptId, accept: Boolean, remember: Boolean) {
        if (closed) return
        val p = pending[connection] ?: return
        if (p.prompt != prompt) return // a tap meant for a question that is gone
        if (!accept) {
            pending.remove(connection)
            freeStage(p)
            refuse(connection, p, RejectReason.DENIED)
            return
        }
        if (p.stage != Stage.Consent) return // already approved
        // Reach was turned off while the prompt was up.
        if (p.viaRelay && !reachOn) {
            pending.remove(connection)
            refuse(connection, p, RejectReason.DENIED)
            return
        }
        // Over a relay nothing is remembered, whatever the sender or the screen says.
        p.remember = remember && !p.viaRelay
        try {
            approve(connection, p)
        } catch (t: Throwable) {
            // Rust cannot fail here. "busy" asks the sender to try later, without
            // claiming that the person said no or that the code was wrong.
            pending.remove(connection)
            freeStage(p)
            refuse(connection, p, RejectReason.BUSY)
            rethrowIfError(t)
        }
    }

    /**
     * Reach on or off (gate.rs `reach.is_on()`, `reach_turned_off`). Turning it
     * off refuses (`denied`) every relayed request still waiting for Allow or
     * the code; a sender from this network keeps its prompt, and senders already
     * on screen stay.
     */
    fun setReach(on: Boolean) {
        if (closed) return
        reachOn = on
        if (on) return
        pending.filterValues { it.viaRelay }.keys.toList().forEach { connection ->
            val p = pending.remove(connection) ?: return@forEach
            freeStage(p)
            refuse(connection, p, RejectReason.DENIED)
        }
    }

    /** The connection went away (the Rust liveness tick). Its prompt, code or session ends. */
    fun connectionClosed(connection: ConnectionId) {
        if (closed) return
        prompted.remove(connection)
        pending.remove(connection)?.let {
            freeStage(it)
            resetStatus()
        }
        if (isAdmitted(connection)) tearDown(connection, SessionEndReason.NETWORK_LOST)
    }

    /** The person takes one sender off the screen. The others carry on. */
    fun endSession(connection: ConnectionId) {
        if (!closed) tearDown(connection, SessionEndReason.USER_STOPPED)
    }

    /**
     * The server this gate served has stopped. Every prompt and code leaves the
     * screen and its handle is freed, every session is forgotten, and from now
     * on the gate ignores every call: connection ids restart with a new server.
     * Nothing is sent; the server's connections are gone with it.
     */
    fun close() {
        if (closed) return
        closed = true
        pending.values.forEach(::freeStage)
        pending.clear()
        prompted.clear()
        active.clear()
        cooldowns.clear()
        status = GateStatus.Waiting
    }

    // ── gate.rs ──

    private fun handleSessionRequest(
        connection: ConnectionId,
        peer: InetAddress,
        viaRelay: Boolean,
        r: SignalingMessage.SessionRequest,
    ) {
        if (r.protocolVersion != PROTOCOL_VERSION) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.VERSION_MISMATCH))
            return
        }
        // A files-only request is not served here: refused, whatever codecs it
        // names, so nobody is asked about a cast for it.
        if (r.filesOnly || "h264" !in r.capabilities.videoCodecs) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.NO_COMPATIBLE_CODECS))
            return
        }
        // A sender already on screen, or one with a prompt: ignored, so the name
        // cannot change under the person's click. The first request stays.
        if (isAdmitted(connection) || pending.containsKey(connection)) return

        // One prompt for each connection. Else a sender could withdraw its request
        // and ask again, with another name, till somebody presses Allow.
        if (connection in prompted) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.BUSY))
            closeQuietly(connection)
            return
        }

        // A pipe which the relay handed over just before Reach was turned off.
        if (viaRelay && !reachOn) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.BUSY))
            closeQuietly(connection)
            return
        }

        // A source which was just refused gets no prompt. The reply says how long
        // is left, to the address that has to wait and about its own wait only.
        cooldownLeft(peer)?.let { waitSecs ->
            deliver(connection, SignalingMessage.SessionReject(RejectReason.BUSY, waitSecs))
            closeQuietly(connection)
            return
        }
        if (active.size >= config.maxScreens) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.BUSY))
            return
        }
        // A prompt on screen is as exclusive as a session.
        if (pending.isNotEmpty()) {
            deliver(connection, SignalingMessage.SessionReject(RejectReason.BUSY))
            return
        }

        val framerate = minOf(r.capabilities.maxFramerate ?: config.framerate, config.framerate)
        val p = Pending(
            peer = peer,
            viaRelay = viaRelay,
            displayName = r.displayName,
            framerate = framerate,
            audio = "opus" in r.capabilities.audioCodecs,
            senderId = r.senderId,
            paired = r.paired,
            prompt = nextPrompt(),
        )
        pending[connection] = p
        prompted += connection
        status = GateStatus.PendingConsent(r.displayName, connection, p.prompt, viaRelay)
    }

    /** After Allow: a remembered sender is challenged, anyone else gets a code. */
    private fun approve(connection: ConnectionId, p: Pending) {
        // As Rust's PairedStore, a store that cannot be read counts as "not
        // remembered": the sender is asked for the code instead.
        // A copy of a remembered secret plus a Reach ID must not skip the code.
        val saved = if (p.paired && !p.viaRelay) {
            try {
                remembered.secret(p.senderId)?.copyOf()
            } catch (e: Exception) {
                onFailure(e)
                null
            }
        } else {
            null
        }
        if (saved != null) {
            val handle = try {
                engine.authStart(PairingEngine.RECEIVER, saved, fingerprintBytes)
            } finally {
                saved.fill(0) // our copy, never the store's array
            }
            p.stage = Stage.Remembered(handle) // from here a failure frees it
            val nonce = ascii(engine.authNonce(handle))
            send(connection, SignalingMessage.AuthChallenge(nonce))
            // The prompt is answered. Nothing more to show till the proof comes.
            status = GateStatus.Waiting
            return
        }

        val handle = engine.startReceiver(fingerprintBytes)
        p.stage = Stage.Code(handle)
        val codeBytes = engine.code(handle)
        val code = try {
            ascii(codeBytes)
        } finally {
            codeBytes.fill(0)
        }
        val message = ascii(engine.message(handle))
        send(connection, SignalingMessage.PairingChallenge(message))
        // The code is a new question: a tap meant for the prompt cannot answer it.
        p.prompt = nextPrompt()
        status = GateStatus.ShowingCode(p.displayName, code, connection, p.prompt, p.viaRelay)
    }

    /** One try: a wrong or broken answer ends the request, so each guess needs a new Allow. */
    private fun handleCodeAnswer(connection: ConnectionId, message: String, proof: String) {
        val p = pending[connection]
        val stage = p?.stage as? Stage.Code ?: return // not asked for: ignored
        pending.remove(connection)
        val handle = stage.handle

        var confirm: String? = null
        var secret: ByteArray? = null
        var fatal: Throwable? = null
        try {
            engine.finish(handle, message.toByteArray(Charsets.US_ASCII))
            if (engine.checkProof(handle, proof.toByteArray(Charsets.US_ASCII))) {
                confirm = ascii(engine.makeProof(handle))
                if (p.remember) {
                    // Remembering is best effort, as in Rust (gate.rs: a failed
                    // `remember` is logged and the sender is still let in).
                    secret = try {
                        engine.rememberedSecret(handle)
                    } catch (e: Exception) {
                        onFailure(e)
                        null
                    }
                }
            }
        } catch (e: Throwable) {
            // A throw from the engine is a failed proof, never a pass.
            confirm = null
            if (e is Exception) onFailure(e) else fatal = e
        } finally {
            freeQuietly(handle)
        }
        if (confirm == null) {
            secret?.fill(0)
            refuse(connection, p, RejectReason.WRONG_CODE)
            fatal?.let { throw it }
            return
        }
        // The right code is no reason to let in a sender from the relay once Reach is off.
        if (p.viaRelay && !reachOn) {
            secret?.fill(0)
            refuse(connection, p, RejectReason.DENIED)
            return
        }

        try {
            send(connection, SignalingMessage.PairingConfirm(confirm, fingerprint))
            admit(connection, p)
        } catch (t: Throwable) {
            secret?.fill(0)
            refuse(connection, p, RejectReason.WRONG_CODE)
            rethrowIfError(t)
            return
        }
        secret?.let { s ->
            rememberOnce(p.senderId, s)
            s.fill(0)
        }
    }

    /** The sender picks its own id, so it must never replace a saved entry. */
    private fun rememberOnce(senderId: String, secret: ByteArray) {
        try {
            if (remembered.secret(senderId) == null) remembered.remember(senderId, secret.copyOf())
        } catch (e: Exception) {
            // A store that cannot be read is not written either: it might hold
            // another device's entry under this id.
            onFailure(e)
        }
    }

    private fun handleRememberedAnswer(connection: ConnectionId, senderNonce: String, proof: String) {
        val p = pending[connection]
        val stage = p?.stage as? Stage.Remembered ?: return // not asked for: ignored
        pending.remove(connection)
        val handle = stage.handle

        var ours: String? = null
        var fatal: Throwable? = null
        try {
            engine.authSetPeerNonce(handle, senderNonce.toByteArray(Charsets.US_ASCII))
            if (engine.authCheck(handle, proof.toByteArray(Charsets.US_ASCII))) ours = ascii(engine.authProof(handle))
        } catch (e: Throwable) {
            ours = null
            if (e is Exception) onFailure(e) else fatal = e
        } finally {
            freeQuietly(handle)
        }
        if (ours == null) {
            refuse(connection, p, RejectReason.NOT_PAIRED)
            fatal?.let { throw it }
            return
        }
        try {
            send(connection, SignalingMessage.AuthConfirm(ours))
            admit(connection, p)
        } catch (t: Throwable) {
            refuse(connection, p, RejectReason.NOT_PAIRED)
            rethrowIfError(t)
        }
    }

    /**
     * Refuses a request already taken out of [pending] with its handle freed:
     * reply, close, cool-down, and the prompt or code leaves the screen. Each
     * step runs even if the transport throws.
     */
    private fun refuse(connection: ConnectionId, p: Pending, reason: RejectReason) {
        try {
            deliver(connection, SignalingMessage.SessionReject(reason))
            closeQuietly(connection)
        } finally {
            // A relayed sender's address is its own and never comes back: the
            // wait before the next Reach ID does this job (reach.rs). Counting it
            // would also push real addresses out of the capped table.
            if (!p.viaRelay) startCooldown(p.peer)
            resetStatus()
        }
    }

    /** The whole seconds, rounded up, that [ip] still has to wait after a refusal; null when it need not wait. */
    private fun cooldownLeft(ip: InetAddress): UInt? {
        val left = (cooldowns[ip] ?: return null).until - clock()
        if (left <= 0) return null
        return minOf((left + 999) / 1000, MAX_WAIT_SECS.toLong()).toUInt()
    }

    /** 10 s, doubling on each repeat up to 2 min; forgotten after 10 min; at most 64 entries. */
    private fun startCooldown(ip: InetAddress) {
        val now = clock()
        cooldowns.entries.removeIf { now - it.value.last >= FORGET_AFTER_MS }
        if (cooldowns.size >= MAX_COOLDOWNS && ip !in cooldowns) {
            cooldowns.minByOrNull { it.value.until }?.let { cooldowns.remove(it.key) }
        }
        val delay = cooldowns[ip]?.let { minOf(it.delay * 2, MAX_COOLDOWN_MS) } ?: FIRST_COOLDOWN_MS
        cooldowns[ip] = Cooldown(until = now + delay, delay = delay, last = now)
    }

    /** Starts the session once the sender has crossed both gates. Throws if the accept cannot be sent. */
    private fun admit(connection: ConnectionId, p: Pending) {
        val mine = screen()
        send(
            connection,
            SignalingMessage.SessionAccept(
                receiverId = config.receiverName,
                negotiated = NegotiatedParams(
                    videoCodec = "h264",
                    audioCodec = if (p.audio) "opus" else null,
                    maxBitrateKbps = mine?.maxKbps() ?: config.maxBitrateKbps,
                    framerate = p.framerate,
                    screen = mine,
                ),
                dataChannels = config.dataChannels,
            ),
        )
        active += Admitted(connection, p.displayName, p.framerate, p.audio, p.viaRelay)
        resetStatus()
    }

    private fun tearDown(connection: ConnectionId, reason: SessionEndReason) {
        if (!active.removeIf { it.connection == connection }) return
        try {
            deliver(connection, SignalingMessage.SessionEnd(reason))
            closeQuietly(connection)
        } finally {
            resetStatus()
        }
    }

    /** Back to waiting, unless a prompt or code is on screen: one sender leaving never wipes another's. */
    private fun resetStatus() {
        if (pending.isEmpty()) status = GateStatus.Waiting
    }

    private fun nextPrompt() = PromptId(++lastPrompt)

    private fun freeStage(p: Pending) {
        when (val s = p.stage) {
            is Stage.Code -> freeQuietly(s.handle)
            is Stage.Remembered -> freeQuietly(s.handle)
            Stage.Consent -> Unit
        }
        p.stage = Stage.Consent
    }

    private fun freeQuietly(handle: Long) {
        try {
            engine.free(handle)
        } catch (e: Exception) {
            onFailure(e)
        }
    }

    /** A send the gate's decision depends on: a failure throws to the caller's clean-up. */
    private fun send(connection: ConnectionId, message: SignalingMessage) = transport.send(connection, message)

    /** A send nothing depends on (a refusal, an end, an ability answer): a failure is only reported. */
    private fun deliver(connection: ConnectionId, message: SignalingMessage) {
        try {
            transport.send(connection, message)
        } catch (e: Exception) {
            onFailure(e)
        }
    }

    private fun closeQuietly(connection: ConnectionId) {
        try {
            transport.close(connection)
        } catch (e: Exception) {
            onFailure(e)
        }
    }

    private fun rethrowIfError(t: Throwable) {
        if (t is Exception) onFailure(t) else throw t
    }

    private fun ascii(bytes: ByteArray) = String(bytes, Charsets.US_ASCII)

    private companion object {
        const val FIRST_COOLDOWN_MS = 10_000L
        const val MAX_COOLDOWN_MS = MAX_WAIT_SECS * 1000L
        const val FORGET_AFTER_MS = 600_000L
        const val MAX_COOLDOWNS = 64
    }
}
