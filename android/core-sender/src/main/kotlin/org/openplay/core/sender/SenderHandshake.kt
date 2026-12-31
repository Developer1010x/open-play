package org.openplay.core.sender

import org.openplay.core.protocol.MAX_WAIT_SECS
import org.openplay.core.protocol.NegotiatedParams
import org.openplay.core.protocol.RejectReason
import org.openplay.core.protocol.SignalingMessage

/** The two ends of a signaling connection the handshake needs; [SignalingConnection] is the real one. */
interface SignalingLink {
    /** Sends [message]; false if the connection is gone. */
    fun send(message: SignalingMessage): Boolean

    /** The next message, or null after [timeoutMs] of nothing. */
    fun poll(timeoutMs: Long): SignalingConnection.Incoming?
}

/** What the person at the phone does during a handshake. Called from the share's own thread. */
interface ShareControl {
    /** Stop was pressed. Checked every 200 ms while the receiver is silent. */
    fun isStopped(): Boolean

    /** The receiver wants a code: show the field. */
    fun requestCode()

    /** The code typed since [requestCode], once; null while there is none. */
    fun takeCode(): String?

    /** A line for the status text. */
    fun status(text: String) {}
}

/** The receiver's reply to a session request, when it is not a refusal. */
sealed interface Admission {
    /** The receiver accepted, after it proved itself. */
    data class Accepted(val receiverId: String, val negotiated: NegotiatedParams, val dataChannels: Boolean) : Admission

    /**
     * Not let in for a passing reason: the receiver is busy, or the link dropped.
     * The only outcome a reconnect may retry (and a retry asks Allow again).
     */
    data class NotNow(val reason: String) : Admission
}

/**
 * A share that must not be retried: the person at the receiver said no, the code
 * was wrong, or the receiver could not prove itself. [message] is for the user
 * and never holds a code or a secret.
 */
class ShareRefused(message: String) : Exception(message)

/**
 * The wait for Allow and the proof, both ways: the Kotlin port of
 * `wait_for_session_accept` in
 * `crates/apps/openplay-sender/src/casting/openplay/handshake.rs`, with the same
 * states and the same rule: **a `session_accept` from a receiver which has not
 * proved the code or the remembered secret is refused**, or a fake receiver
 * could just accept and take the screen.
 *
 * There is no timeout that accepts. The receiver is silent while its prompt is
 * up, so Stop and the typed code are checked every 200 ms.
 */
class SenderHandshake(
    private val pairing: SenderPairing,
    /** The fingerprint of the certificate this connection saw: the code is bound to it. */
    private val fingerprint: String,
    /** The secret remembered from an earlier share to this receiver, if any. */
    private val secret: ByteArray?,
    /** Where to remember this receiver after a code; null remembers nothing. */
    private val remembered: RememberedReceivers?,
    private val control: ShareControl,
    private val log: (String) -> Unit = {},
) {
    private sealed interface Proof {
        data object NotAsked : Proof

        class CodeWanted(val challenge: String) : Proof

        class CodeSent(val handle: Long) : Proof

        class SecretSent(val handle: Long) : Proof

        /** The receiver has proved itself. An accept is believed only after this. */
        data object Verified : Proof
    }

    /**
     * Runs the approval till the receiver accepts or the user gives up.
     *
     * @throws ShareRefused for a no, a wrong code, a receiver that fails or skips
     *   its proof, or Stop: none of these may be retried.
     */
    fun waitForAccept(link: SignalingLink): Admission {
        var proof: Proof = Proof.NotAsked
        val closed = Admission.NotNow("Receiver closed the connection")
        fun freeHandle() {
            when (val p = proof) {
                is Proof.CodeSent -> pairing.free(p.handle)
                is Proof.SecretSent -> pairing.free(p.handle)
                else -> {}
            }
        }
        try {
            while (true) {
                if (control.isStopped()) throw ShareRefused("Sharing stopped")

                val wanted = proof
                if (wanted is Proof.CodeWanted) {
                    val code = control.takeCode()
                    if (code != null) {
                        val handle = try {
                            pairing.startSender(code, fingerprint)
                        } catch (_: RuntimeException) {
                            throw ShareRefused("That is not a code. Share again to get a new one")
                        }
                        proof = Proof.CodeSent(handle)
                        val answer = try {
                            val message = pairing.message(handle)
                            pairing.finish(handle, wanted.challenge)
                            SignalingMessage.PairingResponse(message, pairing.makeProof(handle))
                        } catch (_: RuntimeException) {
                            throw ShareRefused("The receiver's code exchange could not be read")
                        }
                        if (!link.send(answer)) return closed
                        control.status(STATUS_CHECKING_CODE)
                    }
                }

                val message = when (val next = link.poll(POLL_MS)) {
                    null -> continue
                    SignalingConnection.Incoming.Closed -> return closed
                    is SignalingConnection.Incoming.Message -> next.message
                }

                when (message) {
                    is SignalingMessage.PairingChallenge -> {
                        // A second challenge on one Allow replaces nothing already sent.
                        if (proof != Proof.NotAsked) throw ShareRefused("The receiver asked for a code twice")
                        control.requestCode()
                        control.status(STATUS_ENTER_CODE)
                        proof = Proof.CodeWanted(message.receiverPubEcdh)
                    }
                    is SignalingMessage.PairingConfirm -> {
                        val sent = proof as? Proof.CodeSent
                            ?: throw ShareRefused("The receiver confirmed a code which was never sent")
                        val ok = try {
                            pairing.checkProof(sent.handle, message.confirm)
                        } catch (_: RuntimeException) {
                            false
                        }
                        if (!ok) throw ShareRefused("The receiver could not prove it knows the code")
                        remembered?.let { store ->
                            try {
                                store.remember(fingerprint, pairing.rememberedSecret(sent.handle))
                            } catch (e: Exception) {
                                log("could not remember this receiver: ${e.javaClass.simpleName}")
                            }
                        }
                        pairing.free(sent.handle)
                        proof = Proof.Verified
                    }
                    is SignalingMessage.AuthChallenge -> {
                        val mine = secret ?: throw ShareRefused("The receiver expects a pairing which this device does not have")
                        if (proof != Proof.NotAsked) throw ShareRefused("The receiver asked for a pairing proof twice")
                        val handle = pairing.authStart(mine, fingerprint)
                        proof = Proof.SecretSent(handle)
                        val answer = try {
                            pairing.authSetPeerNonce(handle, message.nonce)
                            SignalingMessage.AuthResponse(pairing.authNonce(handle), pairing.authProof(handle))
                        } catch (_: RuntimeException) {
                            throw ShareRefused("The receiver's pairing check could not be read")
                        }
                        if (!link.send(answer)) return closed
                    }
                    is SignalingMessage.AuthConfirm -> {
                        val sent = proof as? Proof.SecretSent
                            ?: throw ShareRefused("The receiver confirmed a pairing which was never offered")
                        val ok = try {
                            pairing.authCheck(sent.handle, message.proof)
                        } catch (_: RuntimeException) {
                            false
                        }
                        if (!ok) throw ShareRefused("This is not the receiver paired with earlier")
                        pairing.free(sent.handle)
                        proof = Proof.Verified
                    }
                    is SignalingMessage.SessionAccept -> {
                        if (proof != Proof.Verified) {
                            throw ShareRefused("The receiver accepted without checking the code, so not sharing")
                        }
                        log("session accepted")
                        return Admission.Accepted(message.receiverId, message.negotiated, message.dataChannels)
                    }
                    is SignalingMessage.SessionReject -> {
                        if (message.reason == RejectReason.BUSY) {
                            // No wait of 0 s: that is no wait, and the old words fit.
                            val wait = message.waitSecs?.takeIf { it > 0u }
                            return Admission.NotNow(wait?.let(::describeWait) ?: describe(RejectReason.BUSY))
                        }
                        // The secret is useless now. The next share will ask for a code.
                        if (message.reason == RejectReason.NOT_PAIRED) {
                            try {
                                remembered?.forget(fingerprint)
                            } catch (e: Exception) {
                                log("could not forget the old pairing: ${e.javaClass.simpleName}")
                            }
                        }
                        throw ShareRefused(describe(message.reason))
                    }
                    else -> log("ignoring a pre-session message")
                }
            }
        } finally {
            freeHandle()
        }
    }

    companion object {
        const val POLL_MS = 200L
        const val STATUS_CONNECTING = "Connecting to the receiver..."
        const val STATUS_AWAITING_CONSENT = "Waiting for Allow to be pressed on the receiver..."
        const val STATUS_ENTER_CODE = "Type the code shown on the receiver"
        const val STATUS_CHECKING_CODE = "Checking the code..."

        /**
         * `describe_wait` (handshake.rs): the receiver makes this device wait after a
         * refused try and says for how long. The number is the receiver's, so it is cut
         * to the longest wait a receiver gives. It is only shown, never acted on.
         */
        fun describeWait(secs: UInt): String {
            val shown = minOf(secs, MAX_WAIT_SECS.toUInt())
            val unit = if (shown == 1u) "second" else "seconds"
            return "The receiver asks you to wait $shown $unit after a refused try. Then share again"
        }

        /** `describe_rejection` (handshake.rs). */
        fun describe(reason: RejectReason): String = when (reason) {
            // Also the answer while a refused sender has to wait. A newer receiver gives the
            // seconds then ([describeWait]); an older one does not say which.
            RejectReason.BUSY -> "The receiver cannot take this right now. It may be busy with another device, " +
                "or making you wait after a refused try. Wait a little and share again"
            RejectReason.VERSION_MISMATCH -> "Receiver runs a different OpenPlay version — update both ends"
            RejectReason.NO_COMPATIBLE_CODECS -> "Receiver does not support H.264"
            RejectReason.NOT_PAIRED -> "The old pairing did not match. Share again and type the new code"
            RejectReason.DENIED -> "The person at the receiver declined"
            RejectReason.WRONG_CODE -> "Wrong code. Share again to get a new one"
        }
    }
}
